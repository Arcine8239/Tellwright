//! D1-LEARN model suite: the plan's four cases on the real text model, 3 of 3 runs each. Starts
//! llama-server from the recorded setting. Run with `--features model-tests` under locks/model.
#![cfg(feature = "model-tests")]

use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use whisper_ai::clock::Clock;
use whisper_ai::learn::{condense_week, mode_from_context, RuleChange};
use whisper_ai::llm::{ChildHandle, Queue, Roles, Server, Spawner};
use whisper_ai::models::models_dir;
use whisper_ai::store::{Comment, Store};

const RUNS: usize = 3;

struct Plain;
struct PlainChild(Child);

impl ChildHandle for PlainChild {
    fn pid(&self) -> u32 {
        self.0.id()
    }
    fn kill(&mut self) -> anyhow::Result<()> {
        self.0.kill()?;
        self.0.wait()?;
        Ok(())
    }
}

impl Spawner for Plain {
    fn spawn(&self, mut cmd: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        Ok(Box::new(PlainChild(cmd.spawn()?)))
    }
}

#[derive(Default)]
struct MemStore {
    comments: Mutex<HashMap<String, Vec<Comment>>>,
    sheets: Mutex<HashMap<String, String>>,
}

impl Store for MemStore {
    fn comments(&self, mode: &str) -> anyhow::Result<Vec<Comment>> {
        Ok(self
            .comments
            .lock()
            .unwrap()
            .get(mode)
            .cloned()
            .unwrap_or_default())
    }
    fn add_comment(&self, mode: &str, c: Comment) -> anyhow::Result<()> {
        self.comments
            .lock()
            .unwrap()
            .entry(mode.into())
            .or_default()
            .push(c);
        Ok(())
    }
    fn rulesheet(&self, mode: &str) -> anyhow::Result<String> {
        Ok(self
            .sheets
            .lock()
            .unwrap()
            .get(mode)
            .cloned()
            .unwrap_or_default())
    }
    fn set_rulesheet(&self, mode: &str, text: &str) -> anyhow::Result<()> {
        self.sheets.lock().unwrap().insert(mode.into(), text.into());
        Ok(())
    }
}

struct Now;
impl Clock for Now {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

fn store(sheet: &str, comments: &[(&str, &str)]) -> MemStore {
    let s = MemStore::default();
    s.sheets
        .lock()
        .unwrap()
        .insert("email".into(), sheet.into());
    let list = comments
        .iter()
        .map(|(draft, text)| Comment {
            at: Utc::now() - chrono::Duration::hours(2),
            draft: (*draft).into(),
            text: (*text).into(),
        })
        .collect();
    s.comments.lock().unwrap().insert("email".into(), list);
    s
}

/// One server and queue for the whole suite (each test file is its own process).
fn with_model(f: impl FnOnce(&Queue, usize)) {
    // The model `rulesheet_on` names runs the weekly rulesheet (planner decision 52: E4B).
    let roles = Roles::load().unwrap();
    let r = roles.get(roles.rulesheet_on).clone();
    let start = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain).expect("llama-server starts");
    while !server.ready() {
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let q = Queue::from_recorded(server.url(), &r).with_rulesheet_idle(Duration::ZERO);
    f(&q, r.ctx_size as usize);
}

fn rules_of(change: &RuleChange, before: &str) -> String {
    match change {
        RuleChange::Updated { rulesheet } => rulesheet.clone(),
        RuleChange::Unchanged => before.to_string(),
    }
}

/// Runs one week for `sheet` and `comments`; the rules after it (the old sheet if unchanged), or the error.
fn week(q: &Queue, ctx: usize, sheet: &str, comments: &[(&str, &str)]) -> Result<String, String> {
    let s = store(sheet, comments);
    let log = std::env::temp_dir().join("whisper-learn-models-log");
    condense_week(&s, &Now, q, "email", ctx, &log)
        .map(|out| rules_of(&out, sheet))
        .map_err(|e| format!("{e:#}"))
}

/// Every case is run and printed (the planner reviews the real outputs); failures are listed at the end.
#[test]
fn learn_on_the_real_model() {
    with_model(|q, ctx| {
        let mut failures: Vec<String> = Vec::new();
        let known: Vec<String> = ["email", "chill message", "AI prompt", "notes"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for run in 1..=RUNS {
            // condense_narrows_rule: the rule stays, with the dean's situation as an exception.
            let narrow = week(
                q,
                ctx,
                "- Keep emails short\n",
                &[
                    (
                        "Dear Dean Patel, thanks for the note. Best, Ana",
                        "this one to the dean should be longer and more formal",
                    ),
                    (
                        "Dear Ms Kim, see you Monday. Ana",
                        "emails to senior staff need more detail",
                    ),
                ],
            );
            println!("run {run} narrow: {narrow:?}");
            // Checked in lower case; printed as the model wrote it (decision 31: capitals kept).
            match &narrow.as_ref().map(|s| s.to_lowercase()) {
                Ok(sheet) if !sheet.contains("short") => {
                    failures.push(format!("run {run} narrow: rule dropped: {sheet}"))
                }
                Ok(sheet)
                    if !["dean", "senior", "formal", "manager", "except"]
                        .iter()
                        .any(|w| sheet.contains(w)) =>
                {
                    failures.push(format!("run {run} narrow: no exception added: {sheet}"))
                }
                Ok(_) => {}
                Err(e) => failures.push(format!("run {run} narrow: error {e}")),
            }

            // condense_removes_rule: comments that flatly reverse the rule remove it.
            let before = "- Keep emails short\n- Sign off with Cheers\n";
            let remove = week(
                q,
                ctx,
                before,
                &[
                    (
                        "Hi Bo, ok. Cheers, Ana",
                        "stop making them short, I want full detail in every email",
                    ),
                    (
                        "Hi Li, fine. Cheers, Ana",
                        "too short again, never cut my emails down",
                    ),
                ],
            );
            println!("run {run} remove: {remove:?}");
            match &remove.as_ref().map(|s| s.to_lowercase()) {
                Ok(sheet) if sheet.contains("- keep emails short") => failures.push(format!(
                    "run {run} remove: the reversed rule stayed: {sheet}"
                )),
                Ok(sheet) if !sheet.contains("cheers") => {
                    failures.push(format!("run {run} remove: untouched rule lost: {sheet}"))
                }
                Ok(_) => {}
                Err(e) => failures.push(format!("run {run} remove: error {e}")),
            }

            // mode_from_context: a known mode, and a new one.
            for (context, want) in [
                ("I need an email for the landlord", "email"),
                ("I am drafting a cover letter", "cover letter"),
            ] {
                let got = mode_from_context(q, context, &known).map_err(|e| format!("{e:#}"));
                println!("run {run} mode {context:?}: {got:?}");
                if got.as_deref() != Ok(want) {
                    failures.push(format!(
                        "run {run} mode {context:?}: {got:?}, want {want:?}"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} failures:\n{}",
            failures.len(),
            failures.join("\n")
        );
    });
}
