//! IPC for the agent: the commands the icon, panel and dashboard send, and the `agent` event.
//! Stubs; t8 Task 2 (G3-CORE) fills the bodies. Registered once in `ipc/mod.rs`.

use super::offmain;
use super::write_lost::lost;
use crate::agent::{emit, AgentState};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};

/// The agent icon's state. `Off`: work mode is off. `Error`: the agent can't run (`detail` says why,
/// for example "Node not found").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    Off,
    Idle,
    Busy,
    Waiting,
    Error,
}

/// The icon's state and its badge (pending requests): `agent_state` returns it and the `State`
/// event carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentStateBadge {
    pub state: AgentStatus,
    pub badge: u32,
    /// Plain words for the user when `state` is `Error`; otherwise none.
    pub detail: Option<String>,
    /// Q5 (the orchestrator's answer): what `badge` counts, so its tooltip can say so. `badge` is
    /// always their sum.
    #[serde(default)]
    pub parts: BadgeParts,
}

/// The parts of the agent badge (Q5): each is a number of jobs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BadgeParts {
    /// Jobs with a request waiting for the user's OK.
    pub asks: u32,
    /// Jobs paused at their $2, waiting for "Continue?".
    pub paused: u32,
    /// Finished jobs (done or failed) the user hasn't opened since they ended. Declined and cancelled
    /// jobs aren't counted.
    pub unopened: u32,
}

/// What the core tells the UI about the agent, sent as the `agent` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum AgentEvent {
    State(AgentStateBadge),
    Request {
        id: String,
    },
    Log {
        job: String,
        text: String,
    },
    TabChanged {
        id: i64,
    },
    /// t6-31: a step was added to a job's timeline, or one changed (an approval answered).
    Step {
        job: String,
        seq: u32,
    },
}

// The event's name is fixed by the contract (docs/room/plans/t8.md), not derived from the type name.
impl tauri_specta::Event for AgentEvent {
    const NAME: &'static str = "agent";
}

/// Daylight: what the agent's quick select shows. `agent_quick_read` reads it; the `agent-quick`
/// event carries it whenever it changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuickRead {
    /// Every job not ended, newest first.
    pub running: Vec<QuickTask>,
    /// Up to three chats, the one used last first.
    pub recent: Vec<QuickChat>,
    /// Jobs waiting on the user: an approval request, or the spending limit ("Continue?").
    pub waiting: u32,
    /// The job that ended last was done with nothing failed, refused or stopped.
    pub clean_end: bool,
}

impl tauri_specta::Event for QuickRead {
    const NAME: &'static str = "agent-quick";
}

/// Daylight: a job not ended, as the quick select shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuickTask {
    pub job: String,
    /// Its chat; none for a job that isn't part of one.
    pub thread: Option<String>,
    /// The chat's title, else the job's first line.
    pub title: String,
    /// The agent's latest own line, else the latest step's title.
    pub step: Option<String>,
    /// The last thing it did failed.
    pub step_failed: bool,
    /// It needs the user's yes. The quick select only opens the chat; it never answers.
    pub waiting: bool,
}

/// Daylight: how a recent chat stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum QuickStatus {
    NeedsYou,
    Working,
    Done,
    Failed,
    Stopped,
}

/// Daylight: a recent chat, as the quick select shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QuickChat {
    pub thread: String,
    pub title: String,
    pub status: QuickStatus,
    /// When it was used last (RFC 3339).
    pub at: String,
}

/// A dashboard change, as the sidecar sends it and as the UI's own edits arrive (t8 "Dashboard ops").
/// Blocks address tabs by id; `AddTab` creates a tab and `agent_dashboard_apply` returns its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DashboardOp {
    /// On the wire `create_tab`, the name the sidecar protocol (t8 Task 1) uses.
    #[serde(rename = "create_tab")]
    AddTab {
        name: String,
    },
    AddBlock {
        tab: i64,
        block_type: String,
        fields: serde_json::Value,
    },
    UpdateBlock {
        block_id: i64,
        fields: serde_json::Value,
        /// The block version this edit was based on; a stale one is refused (`stale`). The UI always
        /// sends it; so does the agent (vb-hunt-a-M9), whose update without one is refused too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_version: Option<i64>,
    },
    RemoveBlock {
        block_id: i64,
    },
    /// Adds rows at the end of a `table` (objects keyed by column) or `notes_table` (arrays of
    /// strings), changing nothing already there (ruling R1).
    AppendRows {
        block_id: i64,
        rows: Vec<serde_json::Value>,
    },
    /// Adds items at the end of a list-like block (`list`, `checklist`, `bookmarks`, `activity_feed`,
    /// `log`, `timeline`, `headlines`), or cards to the `column` (by name) of a `kanban` (ruling R1).
    AppendItems {
        block_id: i64,
        items: Vec<serde_json::Value>,
        column: Option<String>,
    },
    /// The UI pins a block to the HUD, or unpins it (t8 Task 4).
    PinBlock {
        block_id: i64,
        pinned: bool,
    },
}

/// One pending approval request, for the panel. Times are RFC 3339 text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RequestRow {
    /// The `tool_use_id`, stable across sidecar restarts.
    pub id: String,
    pub job: String,
    pub tool: String,
    pub summary: String,
    pub created_at: String,
    /// Open for over 24 h; still pending, never auto-denied.
    pub stale: bool,
    /// The whole action, escaped (t8-vf-90). The panel shows it in full; Allow stays off until it has.
    pub detail: Option<String>,
    /// t6-26 G12: for a browser action on one element, the element as the latest snapshot names it.
    pub element: Option<ElementInfo>,
    /// t6-26 G12: a browser element action whose element the snapshot doesn't show (still asked).
    pub element_unknown: bool,
    /// t6-26 G12: the page a browser action is on, when known.
    pub page: Option<PageInfo>,
    /// t6-26 G12: it could send, pay, post or delete (a send-like name or label), or it is unknown.
    pub risky: bool,
    /// t6-27 G15: what kind of action, when it isn't an element action: "script" for a page script.
    pub action: Option<String>,
    /// t6-27 G15: a page script's code, escaped and capped (the whole input is in `detail`).
    pub code: Option<String>,
    /// t6-32 (decision 71): why it asks: "sends to people", "money", "deletes", "account or
    /// settings", "form submit", "unknown element"...
    pub rule: Option<String>,
    /// d264 chat: what a Save card is about (its tool is `save_table`): the target, the table's size and
    /// whether it replaces a file. None for every other request.
    pub save: Option<SaveInfo>,
}

/// d264 chat: the facts a Save card shows, read from the approval's stored input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SaveInfo {
    pub kind: SaveKind,
    /// The file's full path (a CSV) or the note's name (a note).
    pub path: String,
    /// Data rows, the header not counted.
    pub rows: u32,
    pub columns: u32,
    /// What will be written, in bytes.
    pub bytes: u32,
    /// Cells the CSV guard prefixed with a quote because a spreadsheet could read them as a formula.
    pub guarded_cells: u32,
    /// The file or note already exists and will be replaced.
    pub replaces: bool,
    /// d319: the folder written to (a note's is the notes folder) syncs to the cloud, so the file gets uploaded.
    pub synced: bool,
}

/// t6-26 G12: an element on a web page, as its snapshot names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ElementInfo {
    pub role: String,
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
}

/// t6-26 G12: a web page's title and URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PageInfo {
    pub title: String,
    pub url: String,
}

/// One `agent_log` line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LogRow {
    pub id: i64,
    pub job: String,
    pub at: String,
    pub text: String,
}

/// One agent job (the `agent_jobs` table).
// No Eq: the cost is an f64 (t6-26 G7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobRow {
    pub id: String,
    pub text: String,
    /// "queued", "running", "waiting", "paused", "done", "error", "cancelled", "ceiling", or
    /// "declined" (the user said no and nothing succeeded after it; any answer is kept; #12 F1).
    /// d195: "not_responding" in the Jobs list for a running job the sidecar has said nothing about
    /// for 3 minutes (shown only; it is stored as "running").
    pub status: String,
    pub created_at: String,
    pub due_at: Option<String>,
    pub late: bool,
    /// What this job cost so far, in US dollars (t6-26 G7).
    pub cost_usd: f64,
    /// t6-31 (decision 70): the final answer's first line, or why it failed or stopped.
    pub headline: Option<String>,
    /// "typed", "voice" or "schedule".
    pub source: String,
    /// The models it used, in the order it first used them.
    pub models: Vec<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub input_tokens: u32,
    pub output_tokens: u32,
    /// The user has opened it since it ended (or it hasn't ended).
    pub seen: bool,
    /// When the user last opened it (vb-t6-31-M3: the latest open, for Dict Backend's notices).
    pub seen_at: Option<String>,
    /// It ended and is the end of its chat (or has none), so `agent_job_reply` takes a reply.
    pub can_reply: bool,
}

/// d264 chat: one chat with the agent, a thread of jobs. Its title is the first message (cut at 60
/// characters) until the user renames it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThreadRow {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    /// A job of this thread is queued, running, paused or waiting on a request: the next message
    /// waits for it (one job in flight per thread).
    pub busy: bool,
    /// A job of this thread waits on the user: an approval request, or its spending limit ("Continue?").
    /// The list shows "needs you" for every chat, not only the open one.
    pub waiting: bool,
    /// How many messages (jobs) the thread holds.
    pub messages: u32,
}

/// d264 chat: one message of a thread, the user's words and the job that answers it. The job's
/// steps and its answer come from `agent_job_steps(job)`, as they do for any job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ThreadMessage {
    pub job: String,
    /// The user's message alone: never the earlier turns the agent was shown with it.
    pub text: String,
    /// The job's status, as in `JobRow.status`.
    pub status: String,
    pub created_at: String,
    /// The answer's first line, or why the job failed or stopped (`JobRow.headline`).
    pub headline: Option<String>,
}

/// d264 chat: a thread and its messages, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ThreadView {
    pub thread: ThreadRow,
    pub messages: Vec<ThreadMessage>,
}

/// d264 chat: what `agent_chat_send` made: the thread (new when none was named) and the job that
/// answers the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChatSent {
    pub thread: String,
    pub job: String,
}

/// d264 chat: what a table is saved as. A CSV file goes where the user picks in the native dialog;
/// a note goes through the notes path (`write_note`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SaveKind {
    Csv,
    Note,
}

/// d264 chat: the result of starting a save. `request` is the approval card the core opened (the
/// exact file, rows and size; decided through `agent_request_decide`), or `None` when the user
/// cancelled the native dialog (the table stays as it was and nothing was asked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SaveStarted {
    pub request: Option<String>,
}

/// t6-31: how the t6-32 gate decided a step: on its own, or it asked, and the rule behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepDecision {
    pub auto: bool,
    pub rule: String,
}

/// t6-31 (decision 70): one step of a job's timeline. Nothing is filtered out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobStep {
    pub seq: u32,
    pub at: String,
    /// "reasoning", "text", "tool", "approval", "error", "route", "answer" or "screenshot".
    pub kind: String,
    pub model: Option<String>,
    pub title: String,
    /// A tool's input, up to 4 KB (marked when cut).
    pub input: Option<String>,
    /// One line, up to 300 characters.
    pub result_summary: Option<String>,
    /// Up to 32 KB; the size limits may later drop it (it then says so).
    pub result_full: Option<String>,
    /// Claude's reasoning summary, up to 16 KB.
    pub thinking: Option<String>,
    /// "ok", "error", "waiting", "approved", "denied" or "info".
    pub status: String,
    /// The tool's own run time (for an asked call, from the user's yes to its result).
    pub duration_ms: Option<u32>,
    /// The #11 live findings (F5): how long the call waited for the user's yes (none when it didn't).
    pub wait_ms: Option<u32>,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cost_usd: f64,
    pub decided: Option<StepDecision>,
    /// An approval's answer: "user", "stop_all", "schedule" (its repeating job was cancelled) or "stop"
    /// (d195: the user stopped the job), and when.
    pub answered_by: Option<String>,
    pub answered_at: Option<String>,
    /// An approval step's request (its tool_use_id), for agent_request_decide.
    pub request_id: Option<String>,
}

/// One recurring job (the `schedules` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ScheduleRow {
    pub id: i64,
    pub text: String,
    pub every: String,
    pub next_run: String,
}

/// Schedules and job runs, late ones marked, for the panel.
// No Eq: the cost is an f64 (t6-26 G7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentJobs {
    pub schedules: Vec<ScheduleRow>,
    pub jobs: Vec<JobRow>,
    /// t6-30: repeating jobs missed while Whisper wasn't running (or with the wake setting off), one
    /// per job: "Missed while Whisper was off: <text>, <due_at>. Run now / Skip".
    pub missed: Vec<MissedRow>,
    /// t6-32 (decision 71): what the agent spent today, and the daily cap it stops at (US dollars).
    pub spent_today_usd: f64,
    pub spend_cap_usd: f64,
    /// What every job has cost so far, in US dollars (t6-26 G7: the Agent page's running total).
    pub spent_usd: f64,
}

/// t6-30: a repeating job's run missed while Whisper wasn't running; several collapse into one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MissedRow {
    pub schedule_id: i64,
    pub text: String,
    /// The latest missed time, RFC 3339.
    pub due_at: String,
    /// P0 (installer #10, item 6): why it was missed: "whisper_closed" (it was due before this
    /// Whisper started) or "work_mode_off" (Whisper was running, with work mode off and scheduled
    /// jobs set not to run then).
    pub reason: String,
}

/// agent-12 CL-6: a lesson's words, as a job saves them or the user edits them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LessonText {
    /// The site it is about, a bare name.
    pub site: Option<String>,
    /// The shortcut it is about.
    pub shortcut: Option<String>,
    pub problem: String,
    pub cause: String,
    pub worked: String,
}

/// agent-12 CL-6: one saved lesson. Times are RFC 3339.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Lesson {
    pub id: i64,
    /// The job that saved it.
    pub job: String,
    pub site: Option<String>,
    pub shortcut: Option<String>,
    pub problem: String,
    pub cause: String,
    pub worked: String,
    pub created_at: String,
    /// When it was last saved, edited or given to a job.
    pub updated_at: String,
}

/// One saved shortcut: a name and its steps as the user wrote them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Shortcut {
    pub name: String,
    pub steps: String,
}

/// One dashboard tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TabRow {
    pub id: i64,
    pub name: String,
    pub position: i32,
}

/// One dashboard block; `fields` follows its `block_type` in the block registry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct BlockRow {
    pub id: i64,
    pub tab: i64,
    pub block_type: String,
    pub fields: serde_json::Value,
    pub pinned: bool,
    /// Who made the block: `agent` or `user` (ruling R1). Set by the core, never by `fields`.
    pub origin: BlockOrigin,
    /// The user has edited this block in the UI since it was made (pinning doesn't count).
    pub user_edited: bool,
    /// Bumped by every change to `fields`; an edit names the version it was based on.
    pub version: i64,
}

/// Who made a dashboard block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum BlockOrigin {
    Agent,
    User,
}

/// The tabs, plus the asked-for tab's blocks (none when no tab is given).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct Dashboard {
    pub tabs: Vec<TabRow>,
    pub blocks: Vec<BlockRow>,
}

/// A read's error text as an error: a read is never a lost change (d197).
fn read<T>(r: Result<T, String>) -> anyhow::Result<T> {
    r.map_err(anyhow::Error::msg)
}

// d197: every command runs off the main thread (`offmain`), so none waits there on the agent's
// lock or on whisper.db. A read goes through `blocking`; the user's change through `saving`, which
// also tells the user what wasn't saved (`write_lost::lost`) if its write finally fails.

/// The shown approval requests, oldest first.
#[tauri::command]
#[specta::specta]
pub async fn agent_requests_list(app: AppHandle) -> Result<Vec<RequestRow>, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().requests())).await
}

/// The user's yes or no to a request. A request never times out into a no.
#[tauri::command]
#[specta::specta]
pub async fn agent_request_decide(app: AppHandle, id: String, allow: bool) -> Result<(), String> {
    offmain::saving(&app, lost("agent_request_decide"), move |app| {
        let events = app.state::<AgentState>().decide(&id, allow)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// The newest `limit` log lines (at most 1000), newest first.
#[tauri::command]
#[specta::specta]
pub async fn agent_log(app: AppHandle, limit: u32) -> Result<Vec<LogRow>, String> {
    offmain::blocking(&app, move |app| read(app.state::<AgentState>().log(limit))).await
}

/// Schedules and recent job runs, late ones marked.
#[tauri::command]
#[specta::specta]
pub async fn agent_jobs_list(app: AppHandle) -> Result<AgentJobs, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().jobs())).await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_shortcuts_list(app: AppHandle) -> Result<Vec<Shortcut>, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().shortcuts())).await
}

/// Saves a shortcut from the editor (a new name, or new steps for an existing one).
#[tauri::command]
#[specta::specta]
pub async fn agent_shortcut_save(
    app: AppHandle,
    name: String,
    steps: String,
) -> Result<(), String> {
    offmain::saving(&app, lost("agent_shortcut_save"), move |app| {
        app.state::<AgentState>().save_shortcut(&name, &steps)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_shortcut_delete(app: AppHandle, name: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_shortcut_delete"), move |app| {
        app.state::<AgentState>().delete_shortcut(&name)
    })
    .await
}

/// The tabs, plus one tab's blocks when `tab` is given.
#[tauri::command]
#[specta::specta]
pub async fn agent_dashboard_get(app: AppHandle, tab: Option<i64>) -> Result<Dashboard, String> {
    offmain::blocking(&app, move |app| {
        read(app.state::<AgentState>().dashboard(tab))
    })
    .await
}

/// The user's own dashboard change. Returns the id an `AddTab` or `AddBlock` created, else `None`.
/// Any edit marks the block `user_edited`; pinning doesn't. Errors are the op codes
/// (`unknown block_type`, `too_large`, `bad_url`, `invalid_fields: ...`, `not_found`, ...).
#[tauri::command]
#[specta::specta]
pub async fn agent_dashboard_apply(app: AppHandle, op: DashboardOp) -> Result<Option<i64>, String> {
    offmain::saving(&app, lost("agent_dashboard_apply"), move |app| {
        let (id, events) = app.state::<AgentState>().apply(&op)?;
        emit(&app, events);
        Ok(id)
    })
    .await
}

/// Whether `WHISPER_ANTHROPIC_API_KEY` is set (first-run onboarding). Only a bool: never the key.
/// d197: it reads the key store (the environment and the registry), not whisper.db, but runs off
/// the main thread too, so a slow registry read can't hold a window.
#[tauri::command]
#[specta::specta]
pub async fn agent_key_present(app: AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |_| Ok(crate::agent::key_present())).await
}

/// The icon's state and badge.
#[tauri::command]
#[specta::specta]
pub async fn agent_state(app: AppHandle) -> Result<AgentStateBadge, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().state())).await
}

/// A job from the user. It runs now in work mode, else when work mode turns on.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_send(app: AppHandle, text: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_send"), move |app| {
        let events = app.state::<AgentState>().send_job(&text)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// A job from a dashboard block's button. Like `agent_job_send`, but its words are not the user's own
/// (the block holds them), so they never count as typed.
#[tauri::command]
#[specta::specta]
pub async fn agent_block_job_send(app: AppHandle, text: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_block_job_send"), move |app| {
        let events = app.state::<AgentState>().send_job_from(&text, "block")?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// Retry for a failed job: runs that job's own text again. It carries no job text, so there is
/// nothing new to approve (decision 19).
#[tauri::command]
#[specta::specta]
pub async fn agent_job_retry(app: AppHandle, block_id: i64, job_id: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_retry"), move |app| {
        let events = app.state::<AgentState>().retry_job(block_id, &job_id)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// t6-30: "Run scheduled jobs when work mode is off" (default on).
#[tauri::command]
#[specta::specta]
pub async fn agent_wake_get(app: AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().wake_enabled())).await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_wake_set(app: AppHandle, on: bool) -> Result<(), String> {
    offmain::saving(&app, lost("agent_wake_set"), move |app| {
        app.state::<AgentState>().set_wake_enabled(on)
    })
    .await
}

/// A5: "Open BrowserOS with work mode" (default on).
#[tauri::command]
#[specta::specta]
pub async fn agent_browser_with_work_mode_get(app: AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |app| {
        read(app.state::<AgentState>().browser_with_work_mode())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_browser_with_work_mode_set(app: AppHandle, on: bool) -> Result<(), String> {
    offmain::saving(&app, lost("agent_browser_with_work_mode_set"), move |app| {
        app.state::<AgentState>().set_browser_with_work_mode(on)
    })
    .await
}

/// A5: whether BrowserOS is installed on this PC.
#[tauri::command]
#[specta::specta]
pub async fn agent_browser_installed(app: AppHandle) -> Result<bool, String> {
    offmain::blocking(&app, |app| {
        Ok(app.state::<AgentState>().browser_installed())
    })
    .await
}

/// t6-30: a missed notice's Run now (queued now; a woken run picks it up with work mode off). It
/// can start the sidecar under the agent's lock: off the main thread as well (d197).
#[tauri::command]
#[specta::specta]
pub async fn agent_missed_run(app: AppHandle, schedule_id: i64) -> Result<(), String> {
    offmain::saving(&app, lost("agent_missed_run"), move |app| {
        let state = app.state::<AgentState>();
        emit(&app, state.missed_run(schedule_id)?);
        let on = app.state::<crate::workmode::WorkMode>().state() == crate::workmode::WmState::On;
        state.wake_tick(&app, chrono::Utc::now(), on);
        Ok(())
    })
    .await
}

/// t6-30: a missed notice's Skip.
#[tauri::command]
#[specta::specta]
pub async fn agent_missed_skip(app: AppHandle, schedule_id: i64) -> Result<(), String> {
    offmain::saving(&app, lost("agent_missed_skip"), move |app| {
        let events = app.state::<AgentState>().missed_skip(schedule_id)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// t6-32 (decision 71): Stop all: cancels every running and queued job and denies every pending ask.
/// Returns how many jobs and asks it stopped (0: nothing was running).
#[tauri::command]
#[specta::specta]
pub async fn agent_stop_all(app: AppHandle) -> Result<u32, String> {
    offmain::saving(&app, lost("agent_stop_all"), |app| {
        let (events, stopped) = app.state::<AgentState>().stop_all();
        emit(&app, events);
        stopped
    })
    .await
}

/// t6-32: the daily spend cap in US dollars (default 5).
#[tauri::command]
#[specta::specta]
pub async fn agent_spend_cap_get(app: AppHandle) -> Result<f64, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().spend_cap())).await
}

/// t6-32: sets the daily spend cap, from $0.50 to $50.
#[tauri::command]
#[specta::specta]
pub async fn agent_spend_cap_set(app: AppHandle, usd: f64) -> Result<(), String> {
    offmain::saving(&app, lost("agent_spend_cap_set"), move |app| {
        let events = app.state::<AgentState>().set_spend_cap(usd)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// t6-31 (decision 70): a job's timeline, every step in order.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_steps(app: AppHandle, job: String) -> Result<Vec<JobStep>, String> {
    offmain::blocking(&app, move |app| read(app.state::<AgentState>().steps(&job))).await
}

/// t6-31: the user opened a finished job (it no longer counts as unseen).
#[tauri::command]
#[specta::specta]
pub async fn agent_job_seen(app: AppHandle, job: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_seen"), move |app| {
        let events = app.state::<AgentState>().seen(&job)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// t6-31: the answer to "This job has used $2. Continue?": go on with another $2, or stop.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_continue(app: AppHandle, job: String, go: bool) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_continue"), move |app| {
        let events = app.state::<AgentState>().continue_job(&job, go)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// d195: Stop for one job (offered while it isn't responding). The core ends it, frees its slot and
/// tells the sidecar to cancel it, whether or not the sidecar answers.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_stop(app: AppHandle, job: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_stop"), move |app| {
        let events = app.state::<AgentState>().stop_job(&job)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// t6-31: deletes an ended job and its steps.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_delete(app: AppHandle, job: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_job_delete"), move |app| {
        let events = app.state::<AgentState>().delete_job(&job)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// d264 chat: a message from the user, in a thread (`None` starts a new one). It is one ordinary job
/// made through the same path as `agent_job_send`, so every guard applies (spend cap, ceiling,
/// MAX_RUNNING, stop-all). The thread's earlier turns reach the agent as their own field, never as
/// part of the job's text.
#[tauri::command]
#[specta::specta]
pub async fn agent_chat_send(
    app: AppHandle,
    thread: Option<String>,
    text: String,
) -> Result<ChatSent, String> {
    offmain::saving(&app, lost("agent_chat_send"), move |app| {
        let (sent, events) = app
            .state::<AgentState>()
            .chat_send(thread.as_deref(), &text)?;
        emit(&app, events);
        Ok(sent)
    })
    .await
}

/// A reply to an ended job: a new job in its chat (made for a job without one), which is told what that
/// job did. Refused while the chat is working and for a job the chat has gone on from.
#[tauri::command]
#[specta::specta]
pub async fn agent_job_reply(
    app: AppHandle,
    job: String,
    text: String,
) -> Result<ChatSent, String> {
    offmain::saving(&app, lost("agent_job_reply"), move |app| {
        let (sent, events) = app.state::<AgentState>().job_reply(&job, &text)?;
        emit(&app, events);
        Ok(sent)
    })
    .await
}

/// d264 chat: the chats, newest first (deleted ones are not listed).
/// Daylight: the quick select's running jobs, recent chats and waiting count.
#[tauri::command]
#[specta::specta]
pub async fn agent_quick_read(app: AppHandle) -> Result<QuickRead, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().quick())).await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_threads_list(app: AppHandle) -> Result<Vec<ThreadRow>, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().threads())).await
}

/// d264 chat: one chat and its messages.
#[tauri::command]
#[specta::specta]
pub async fn agent_thread_get(app: AppHandle, thread: String) -> Result<ThreadView, String> {
    offmain::blocking(&app, move |app| {
        read(app.state::<AgentState>().thread(&thread))
    })
    .await
}

/// d264 chat: the user's own title for a chat.
#[tauri::command]
#[specta::specta]
pub async fn agent_thread_rename(
    app: AppHandle,
    thread: String,
    title: String,
) -> Result<(), String> {
    offmain::saving(&app, lost("agent_thread_rename"), move |app| {
        let state = app.state::<AgentState>();
        state.thread_rename(&thread, &title)?;
        state.tell_quick(&app);
        Ok(())
    })
    .await
}

/// d264 chat: deletes a chat. Every job of it that has not ended is stopped first; it can be
/// restored for 30 seconds, then its jobs and files are purged.
#[tauri::command]
#[specta::specta]
pub async fn agent_thread_delete(app: AppHandle, thread: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_thread_delete"), move |app| {
        let events = app.state::<AgentState>().thread_delete(&thread)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

/// d264 chat: brings a deleted chat back (within its 30 seconds).
#[tauri::command]
#[specta::specta]
pub async fn agent_thread_undelete(app: AppHandle, thread: String) -> Result<(), String> {
    offmain::saving(&app, lost("agent_thread_undelete"), move |app| {
        let state = app.state::<AgentState>();
        state.thread_undelete(&thread)?;
        state.tell_quick(&app);
        Ok(())
    })
    .await
}

/// d264 chat: starts saving table number `table` of a job's answer as a CSV file or a note. The
/// core opens the native dialog first (a CSV), then the approval card with the real file, rows and
/// size; the file text is made again by the core from the stored answer, never taken from the UI.
#[tauri::command]
#[specta::specta]
pub async fn agent_save_table(
    app: AppHandle,
    job: String,
    table: u32,
    kind: SaveKind,
    order: Option<Vec<u32>>,
) -> Result<SaveStarted, String> {
    offmain::saving(&app, lost("agent_save_table"), move |app| {
        use tauri_plugin_dialog::DialogExt;
        let state = app.state::<AgentState>();
        let table = table as usize;
        // Checked before the dialog: no dialog for a table that is not there.
        let name = state.save_prepare(&job, table, order.as_deref())?;
        let target = match kind {
            SaveKind::Csv => {
                let picked = app
                    .dialog()
                    .file()
                    .add_filter("CSV file", &["csv"])
                    .set_file_name(name)
                    .blocking_save_file();
                match picked {
                    Some(path) => Some(path.into_path()?),
                    // Cancelled: nothing is asked, and the table stays as it was.
                    None => return Ok(SaveStarted { request: None }),
                }
            }
            SaveKind::Note => None,
        };
        let (request, events) =
            state.save_open(&job, table, kind, target.as_deref(), order.as_deref())?;
        emit(&app, events);
        Ok(SaveStarted {
            request: Some(request),
        })
    })
    .await
}

/// agent-12 CL-6: what the agent learned at walls, the one used last first.
#[tauri::command]
#[specta::specta]
pub async fn lessons_list(app: AppHandle) -> Result<Vec<Lesson>, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().lessons())).await
}

/// The user's edit of a lesson.
#[tauri::command]
#[specta::specta]
pub async fn lesson_update(app: AppHandle, id: i64, lesson: LessonText) -> Result<(), String> {
    offmain::saving(&app, lost("lesson_update"), move |app| {
        app.state::<AgentState>().edit_lesson(id, lesson)
    })
    .await
}

/// The user's delete of a lesson, also the Undo at the end of the job that saved it.
#[tauri::command]
#[specta::specta]
pub async fn lesson_delete(app: AppHandle, id: i64) -> Result<(), String> {
    offmain::saving(&app, lost("lesson_delete"), move |app| {
        app.state::<AgentState>().delete_lesson(id)
    })
    .await
}

/// t6-31: how long agent history is kept: null (always, the default), 30 or 90 days.
#[tauri::command]
#[specta::specta]
pub async fn agent_history_get(app: AppHandle) -> Result<Option<u32>, String> {
    offmain::blocking(&app, |app| read(app.state::<AgentState>().history_days())).await
}

#[tauri::command]
#[specta::specta]
pub async fn agent_history_set(app: AppHandle, days: Option<u32>) -> Result<(), String> {
    offmain::saving(&app, lost("agent_history_set"), move |app| {
        app.state::<AgentState>().set_history_days(days)
    })
    .await
}

/// Cancels a repeating job: the Scheduled tab's Delete, the user's own click, so no approval (t6-27
/// G13). Kept as history; its queued runs are cancelled.
#[tauri::command]
#[specta::specta]
pub async fn agent_schedule_cancel(app: AppHandle, id: i64) -> Result<(), String> {
    offmain::saving(&app, lost("agent_schedule_cancel"), move |app| {
        let events = app.state::<AgentState>().cancel_schedule(id)?;
        emit(&app, events);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blocks_address_tabs_by_id() {
        let op: DashboardOp = serde_json::from_value(
            json!({"op": "add_block", "tab": 3, "block_type": "text", "fields": {"body": "hi"}}),
        )
        .unwrap();
        assert!(matches!(op, DashboardOp::AddBlock { tab: 3, .. }));
        // The sidecar protocol's name for creating a tab.
        let op: DashboardOp =
            serde_json::from_value(json!({"op": "create_tab", "name": "Notes"})).unwrap();
        assert_eq!(
            op,
            DashboardOp::AddTab {
                name: "Notes".into()
            }
        );
    }

    #[test]
    fn state_event_carries_the_agent_state() {
        let badge = AgentStateBadge {
            state: AgentStatus::Waiting,
            badge: 1,
            detail: None,
            parts: BadgeParts {
                asks: 1,
                ..BadgeParts::default()
            },
        };
        assert_eq!(
            serde_json::to_value(AgentEvent::State(badge)).unwrap(),
            json!({"type": "State", "state": "waiting", "badge": 1, "detail": null,
                   "parts": {"asks": 1, "paused": 0, "unopened": 0}})
        );
        let err = AgentStateBadge {
            state: AgentStatus::Error,
            badge: 0,
            detail: Some("Node not found".into()),
            parts: BadgeParts::default(),
        };
        assert_eq!(
            serde_json::to_value(AgentEvent::State(err)).unwrap(),
            json!({"type": "State", "state": "error", "badge": 0, "detail": "Node not found",
                   "parts": {"asks": 0, "paused": 0, "unopened": 0}})
        );
        // Q5: a state without parts (an older sender) still reads, with none.
        let old: AgentStateBadge =
            serde_json::from_value(json!({"state": "idle", "badge": 0, "detail": null})).unwrap();
        assert_eq!(old.parts, BadgeParts::default());
    }

    #[test]
    fn append_ops_parse() {
        let op: DashboardOp = serde_json::from_value(
            json!({"op": "append_rows", "block_id": 5, "rows": [["Dentist", "Tue 3pm"]]}),
        )
        .unwrap();
        assert!(matches!(op, DashboardOp::AppendRows { block_id: 5, .. }));
        let op: DashboardOp =
            serde_json::from_value(json!({"op": "append_items", "block_id": 6, "items": ["milk"]}))
                .unwrap();
        assert!(matches!(op, DashboardOp::AppendItems { block_id: 6, .. }));
    }
}
