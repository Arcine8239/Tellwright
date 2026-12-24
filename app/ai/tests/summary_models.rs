//! The summary model suite: the thorough gate (thoroughness is the only bar, no speed
//! target). The three sparse eval meetings, then the dense 31-minute one, each `RUNS` times on the
//! real text model: every planted fact in every run, no invented figure, a run is within a generous
//! sanity timeout, and the dense meeting's summary is in the word band. The outline, task and
//! flagged-moment answers keep decision 38's tolerance. Starts llama-server from the recorded
//! setting. Run with `--features model-tests` under locks/model.
//!
//! Every sample summary is printed in full past the test harness's capture (the planner reviews
//! them for the prompt go) and kept in `%TEMP%\whisper-summary-samples.md`.
#![cfg(feature = "model-tests")]

mod meeting_evals;

use meeting_evals::{
    check_items, invented_numbers, load, load_dense, load_takeback, print_only, summarise,
    KnownIssue, Meeting, StartDate,
};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    ChildHandle, JobHandle, Llm, Priority, Prompt, Queue, Roles, Sampling, Server, Spawner,
};
use whisper_ai::meeting::summary::{
    absent_sentences, too_many_figure_adds, CUT_SHORT, MAX_FIGURE_ADDS, MAX_RESTORED,
};
use whisper_ai::models::models_dir;

/// Runs of each eval meeting (the planner's gate: every planted fact in 6 of 6).
const RUNS: usize = 6;
/// A generous sanity timeout for one summary, so a hung model can't run forever; there is no speed
/// target.
const SANITY: Duration = Duration::from_secs(30 * 60);
/// The dense meeting has no word band for now (CoS correction): the user decides how long a summary
/// of everything said may be. The gate is the facts (6 of 6), no invented figure and no cut reply;
/// the words per section are printed with every sample.
const BAND: Option<(usize, usize)> = None;

/// The words in each `## ` section of `md`, as "name N" pairs, for the sample header.
fn section_words(md: &str) -> String {
    let mut out: Vec<(String, usize)> = Vec::new();
    for l in md.lines() {
        if let Some(h) = l.strip_prefix("## ") {
            out.push((h.trim().to_string(), 0));
        } else if let Some(last) = out.last_mut() {
            last.1 += l.split_whitespace().count();
        }
    }
    out.iter()
        .map(|(h, n)| format!("{h} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A plain spawner for the test (the app uses the core's supervisor, which also kills on exit),
/// with the summary temperature it launches the server at (`summary_temperature`).
struct Plain(Option<f32>);

/// Decision 50: `summary_temperature`, a per-model key in the recorded setting (the file
/// `$env:WHISPER_RECORDED` names, else the embedded one). Unset means the server's default, 0.8.
/// The suite runs the server at it, since this server serves only the summaries; the app sends it
/// per request once per-request sampling (decision 43) is in.
fn summary_temperature() -> Option<f32> {
    let text = match std::env::var_os("WHISPER_RECORDED") {
        Some(p) if !p.is_empty() => std::fs::read_to_string(p).expect("WHISPER_RECORDED"),
        _ => include_str!("../models/recorded.toml").to_string(),
    };
    let t: toml::Value = toml::from_str(&text).expect("recorded.toml");
    t.get("summary_temperature")
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .map(|v| v as f32)
}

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
    fn exited(&mut self) -> Option<i32> {
        self.0
            .try_wait()
            .ok()
            .flatten()
            .map(|s| s.code().unwrap_or(-1))
    }
}

impl Spawner for Plain {
    /// VC R7-L1: llama-server also keeps prompts in a host-RAM cache (8 GiB by default) and can
    /// restore one after the slot was evicted, which would make the timed runs warm. The suite runs
    /// with that cache off, so every final request is processed from scratch, as at a real stop
    /// (where the final prompt has never been seen). The app's own launch is unchanged.
    fn spawn(&self, mut cmd: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        cmd.args(["--cache-ram", "0"]);
        if let Some(t) = self.0 {
            cmd.args(["--temp".to_string(), t.to_string()]);
        }
        let child = cmd.spawn()?;
        SERVER_PID.store(child.id(), std::sync::atomic::Ordering::SeqCst);
        Ok(Box::new(PlainChild(child)))
    }
}

/// Stops the process `pid` and what it started (taskkill /T), a process of this suite's own, if it
/// is still the program `image` (a PID the system gave to another program since is left alone).
fn kill_pid(pid: u32, image: &str) {
    let _ = Command::new("taskkill")
        .args([
            "/PID",
            &pid.to_string(),
            "/FI",
            &format!("IMAGENAME eq {image}"),
            "/T",
            "/F",
        ])
        .output();
}

/// The PID of the llama-server this suite started (0 before it does), so the watchdog can stop it.
static SERVER_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The watchdog's end: stops the llama-server by its PID first (a plain-spawned child isn't stopped
/// by `exit`, and would keep its model in RAM), says which PID, and ends the suite.
fn stop_server_and_exit(why: &str) -> ! {
    let pid = SERVER_PID.load(std::sync::atomic::Ordering::SeqCst);
    eprintln!("{why}");
    if pid != 0 {
        eprintln!("stopping llama-server, PID {pid}");
        kill_pid(pid, "llama-server.exe");
    }
    std::process::exit(2)
}

/// VB WD-L1: the watchdog can stop a child of the suite by its PID, so a hung llama-server doesn't
/// stay in RAM with its model after the suite exits.
#[test]
fn killing_a_pid_stops_that_process() {
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
        .spawn()
        .expect("a child to stop");
    kill_pid(child.id(), "powershell.exe");
    let started = Instant::now();
    let gone = loop {
        if child.try_wait().expect("try_wait").is_some() {
            break true;
        }
        if started.elapsed() > Duration::from_secs(10) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(gone, "the child is still running after kill_pid");
}

/// VB WK-L1: the PID of a process that is not the program named (a PID the system has given to
/// another program since the server died) is left alone.
#[test]
fn a_pid_of_another_program_is_left_alone() {
    let mut child = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
        .spawn()
        .expect("a child");
    kill_pid(child.id(), "llama-server.exe");
    std::thread::sleep(Duration::from_millis(1500));
    let still_running = child.try_wait().expect("try_wait").is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        still_running,
        "a process that is not llama-server.exe was stopped"
    );
}

/// VB WD-L2: a run that panics is a panic, not a hang: the watchdog doesn't give up (and doesn't
/// stop the server) for it; the panic goes on to fail the test.
#[test]
fn a_panic_in_the_run_is_not_a_hang() {
    let gave_up = std::cell::Cell::new(false);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        within(
            Duration::from_secs(5),
            || -> u32 { panic!("the summary step panicked") },
            || gave_up.set(true),
        )
    }));
    assert!(result.is_err(), "the panic is not swallowed");
    assert!(!gave_up.get(), "a panic is not reported as a hang");
}

/// Runs `f` and gives its answer, or `None` once `limit` has passed without one (a hung model):
/// `give_up` runs at the limit, while `f` is still going, so it can end the process (a run in
/// another thread can't be stopped, and the scope would wait for it).
fn within<T: Send>(
    limit: Duration,
    f: impl FnOnce() -> T + Send,
    give_up: impl FnOnce(),
) -> Option<T> {
    std::thread::scope(|sc| {
        let (tx, rx) = std::sync::mpsc::channel();
        sc.spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(limit) {
            Ok(v) => Some(v),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                give_up();
                None
            }
            // The run ended without an answer: it panicked, and the scope passes that on.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
        }
    })
}

#[test]
fn a_hung_summary_is_given_up_on_at_the_limit() {
    let started = Instant::now();
    let gave_up_at = std::cell::Cell::new(None);
    let hung = within(
        Duration::from_millis(30),
        || {
            std::thread::sleep(Duration::from_millis(600));
            1
        },
        || gave_up_at.set(Some(started.elapsed())),
    );
    assert!(
        hung.is_none(),
        "a run that outlives the limit has no answer"
    );
    let at = gave_up_at.get().expect("give_up ran");
    assert!(
        at < Duration::from_millis(400),
        "given up at {at:?}, not when the run ended"
    );
    assert_eq!(
        within(Duration::from_secs(5), || 7, || panic!("not hung")),
        Some(7)
    );
}

/// Printed past the harness's capture (it only captures the print macros) and kept in the file.
fn show(out: &mut File, text: &str) {
    let _ = std::io::stderr().write_all(text.as_bytes());
    let _ = out.write_all(text.as_bytes());
}

/// One server and queue for the whole suite (each test file is its own process).
fn with_model(f: impl FnOnce(&Queue, u32)) {
    // Meeting summaries run on the meeting model (planner decision 52: [dictation] is E2B).
    let r = Roles::load().unwrap().meeting;
    let temp = summary_temperature();
    eprintln!(
        "summary temperature: {}",
        temp.map_or("the server's default (0.8)".to_string(), |t| t.to_string())
    );
    let start = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain(temp)).expect("llama-server starts");
    while !server.ready() {
        if let Some(why) = server.failed() {
            panic!("llama-server failed to load: {why}");
        }
        assert!(
            start.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let q = Queue::from_recorded(server.url(), &r);
    f(&q, r.ctx_size);
}

/// d335: the queue with every raw model reply of one summary saved as it came, in call order, so the
/// run can later be replayed through a changed check. One file per run:
/// `%TEMP%\whisper-summary-replies-<process>-<meeting>-run<N>.txt`.
struct Saving<'a> {
    q: &'a Queue,
    file: Arc<Mutex<File>>,
    calls: AtomicUsize,
}

impl<'a> Saving<'a> {
    fn new(q: &'a Queue, meeting: &str, run: usize) -> Saving<'a> {
        let path = std::env::temp_dir().join(format!(
            "whisper-summary-replies-{}-{meeting}-run{run}.txt",
            std::process::id()
        ));
        Saving {
            q,
            file: Arc::new(Mutex::new(File::create(path).expect("the replies file"))),
            calls: AtomicUsize::new(0),
        }
    }

    /// Passes the reply on token by token and writes it, with how it ended, before the caller can
    /// see the end.
    fn keep(&self, handle: JobHandle) -> JobHandle {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let file = self.file.clone();
        let (tx, tokens) = crossbeam_channel::unbounded();
        let (done, outcome) = crossbeam_channel::bounded(1);
        let cancel = handle.cancel.clone();
        std::thread::spawn(move || {
            let mut reply = String::new();
            for token in handle.tokens.iter() {
                reply.push_str(&token);
                let _ = tx.send(token);
            }
            let end = handle.outcome();
            let _ = writeln!(
                file.lock().unwrap(),
                "=== call {call}: {end:?} ===\n{reply}"
            );
            let _ = done.send(end);
            drop(tx);
        });
        JobHandle {
            tokens,
            cancel,
            outcome,
        }
    }
}

impl Llm for Saving<'_> {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle {
        self.keep(self.q.submit(prompt, prio))
    }
    fn prefill(&self, prefix: &str) {
        self.q.prefill(prefix);
    }
    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        self.keep(self.q.submit_keyed(prompt, prio, merge_key))
    }
    fn submit_keyed_capped(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: &str,
        max_tokens: u32,
    ) -> JobHandle {
        self.keep(
            self.q
                .submit_keyed_capped(prompt, prio, merge_key, max_tokens),
        )
    }
    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        self.keep(self.q.submit_sampled(prompt, prio, sampling))
    }
}

/// The gate on `meetings`, `RUNS` runs each. Every planted fact must be in every run (zero misses),
/// no figure in a summary may be one the meeting never said, a run must end within `SANITY`, and with
/// a `band` its word count must be inside it. The other answers (outline, tasks, flagged moments)
/// keep decision 38's tolerance: all but one run clean (`runs - 1`) and no item missed twice. Every sample is
/// printed in full; the gate's failures are returned.
fn gate(
    q: &Queue,
    ctx: u32,
    out: &mut File,
    meetings: &[Meeting],
    band: Option<(usize, usize)>,
    runs: usize,
) -> Vec<String> {
    let min_passes = runs.saturating_sub(1).max(1);
    let mut failed = Vec::new();
    let mut every_miss = Vec::new();
    for m in meetings {
        let mut passed = 0;
        let mut known = KnownIssue::default();
        let mut items: BTreeMap<String, usize> = BTreeMap::new();
        for run in 1..=runs {
            let start = Instant::now();
            let saving = Saving::new(q, &m.file, run);
            let s = within(
                SANITY,
                || summarise(&saving, m, ctx),
                || {
                    stop_server_and_exit(&format!(
                        "{} run {run}: no summary after {} s, the model is hung; stopping the suite",
                        m.file,
                        SANITY.as_secs()
                    ))
                },
            )
            .expect("a summary");
            let took = start.elapsed();
            let words = s.markdown.split_whitespace().count();
            // Decision 153 (c): an unnamed ask's wrong owner is printed, not failed.
            let (unnamed, miss): (Vec<_>, Vec<_>) = check_items(m, &s)
                .into_iter()
                .partition(|(item, _)| print_only(item));
            let (unsure, unnamed): (Vec<_>, Vec<_>) = unnamed
                .into_iter()
                .partition(|(item, _)| item.starts_with("unsure owner "));
            let invented = invented_numbers(m, &s);
            // Decision 134 and the orchestrator's A': each sentence the model's summary lacked is
            // named here (test output only, never the app's logs), measured before the backstop, and
            // so is what the backstop added and anything still absent after it.
            let (absent, _) = absent_sentences(&s.markdown, &m.named);
            let before = &s.absent_before;
            let restored = &s.restored;
            // Decision 152: a wrong person fails the run as a lost fact does.
            let (fact_miss, other): (Vec<_>, Vec<_>) = miss
                .iter()
                .partition(|(item, _)| item.starts_with("fact ") || item.starts_with("person "));
            let people_miss = fact_miss
                .iter()
                .filter(|(item, _)| item.starts_with("person "))
                .count();
            show(
                out,
                &format!(
                    "\n\n=== {} run {run}/{runs}: {} fact misses, {people_miss} wrong person, {} unnamed-ask owners (printed, not failed), {} unsure-marked wrong owners (printed, not failed), {} other misses, {} invented \
                     figures, {} absent before the backstop, {} restored, {} absent after, {} context lines, {words} words, {:.1} s ===\nSection words: {}\n\n{}\n\nTasks parsed: {:#?}\nMisses: {:#?}\n\
                     Invented figures: {invented:?}\nAbsent before the backstop: {before:#?}\nRestored: {restored:#?}\nAbsent after: {absent:#?}\n",
                    m.file,
                    fact_miss.len() - people_miss,
                    unnamed.len(),
                    unsure.len(),
                    other.len(),
                    invented.len(),
                    before.len(),
                    restored.len(),
                    absent.len(),
                    s.tasks.iter().filter(|t| t.contains("(context: ")).count(),
                    took.as_secs_f32(),
                    section_words(&s.markdown),
                    s.markdown,
                    s.tasks,
                    miss.iter().map(|(_, d)| d).collect::<Vec<_>>()
                ),
            );
            // Decision 151: every context line and every restored sentence on a line of its own, for
            // VC to read each one.
            for t in s.tasks.iter().filter(|t| t.contains("(context: ")) {
                show(out, &format!("CONTEXT LINE {} run {run}: {t}\n", m.file));
            }
            for r in restored {
                show(out, &format!("RESTORED LINE {} run {run}: {r}\n", m.file));
            }
            for p in &s.people {
                show(out, &format!("PEOPLE LINE {} run {run}: {p}\n", m.file));
            }
            for (_, detail) in &unnamed {
                show(
                    out,
                    &format!("UNNAMED OWNER LINE {} run {run}: {detail}\n", m.file),
                );
            }
            for (_, detail) in &unsure {
                show(
                    out,
                    &format!("UNSURE OWNER LINE {} run {run}: {detail}\n", m.file),
                );
            }
            for (_, detail) in &fact_miss {
                failed.push(format!("{} run {run}: {detail}", m.file));
            }
            if !invented.is_empty() {
                failed.push(format!(
                    "{} run {run}: invented figures {invented:?}",
                    m.file
                ));
            }
            if s.markdown.contains(CUT_SHORT) {
                failed.push(format!(
                    "{} run {run}: a reply was cut at its cap (the summary says so)",
                    m.file
                ));
            }
            // The orchestrator's A': more than the backstop's cap absent fails the run (the cap is
            // never raised), and so does a sentence still absent after it.
            if before.len() > MAX_RESTORED {
                failed.push(format!(
                    "{} run {run}: {} sentences absent before the backstop, more than {MAX_RESTORED}",
                    m.file,
                    before.len()
                ));
            }
            if !absent.is_empty() {
                failed.push(format!(
                    "{} run {run}: {} sentences absent after the backstop",
                    m.file,
                    absent.len()
                ));
            }
            // Decision 224: the figure backstop adds every sentence; more than 16 fails the run.
            show(
                out,
                &format!(
                    "FIGURE ADDS {} run {run}: {} (gate limit {MAX_FIGURE_ADDS})\n",
                    m.file, s.figures_added
                ),
            );
            if let Some(why) = too_many_figure_adds(&s) {
                failed.push(format!("{} run {run}: {why}", m.file));
            }
            if let Some((lo, hi)) = band {
                if !(lo..=hi).contains(&words) {
                    failed.push(format!(
                        "{} run {run}: {words} words, outside {lo}-{hi}",
                        m.file
                    ));
                }
            }
            // d308: Lena's parked start-date ask is counted apart; it neither fails a run nor
            // passes. A start-date line that is not that ask fails outright.
            let mut counted = Vec::new();
            for miss in other {
                let (item, detail) = miss;
                match known.take(m, run, item, detail) {
                    StartDate::Known => show(
                        out,
                        &format!("KNOWN ISSUE LINE {} run {run}: {detail}\n", m.file),
                    ),
                    StartDate::Worse => {
                        failed.push(format!(
                            "{} run {run}: a start-date line that is not the known issue: {detail}",
                            m.file
                        ));
                        counted.push(miss);
                    }
                    StartDate::Other => counted.push(miss),
                }
            }
            let other = counted;
            if other.is_empty() {
                passed += 1;
            }
            for (item, detail) in other {
                *items.entry(item.clone()).or_default() += 1;
                every_miss.push(format!("{} run {run}: {detail}", m.file));
            }
        }
        if m.file == "long-review.toml" {
            show(out, &format!("\n{}\n", known.report(runs)));
            failed.extend(known.over());
        }
        if passed < min_passes {
            failed.push(format!(
                "{}: {passed} of {runs} runs passed the other answers, the gate needs {min_passes}",
                m.file
            ));
        }
        for (item, n) in items {
            if n >= 2 {
                failed.push(format!("{}: {item} missed in {n} of {runs} runs", m.file));
            }
        }
    }
    show(
        out,
        &format!("\n\n=== other answer misses (all runs) ===\n{every_miss:#?}\n"),
    );
    failed
}

#[test]
fn meeting_summaries_on_the_real_model() {
    let path = std::env::temp_dir().join("whisper-summary-samples.md");
    let mut out = File::create(&path).expect("the samples file");
    show(
        &mut out,
        &format!(
            "Meeting summary samples (t7 Task 6), also in {}\n",
            path.display()
        ),
    );
    with_model(|q, ctx| {
        let mut failed = gate(q, ctx, &mut out, &load(), None, RUNS);
        failed.extend(gate(q, ctx, &mut out, &load_dense(), BAND, RUNS));
        failed.extend(gate(q, ctx, &mut out, &load_takeback(), None, RUNS));
        assert!(failed.is_empty(), "{failed:#?}");
    });
}

/// A quick look at the dense meeting alone (decision 106 follow-up): `WHISPER_DENSE_RUNS` runs (2 if
/// unset) under the same gate, to see a fix before the full run.
#[test]
fn dense_meeting_quick_check_on_the_real_model() {
    let runs = std::env::var("WHISPER_DENSE_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let path = std::env::temp_dir().join("whisper-summary-samples-dense.md");
    let mut out = File::create(&path).expect("the samples file");
    show(
        &mut out,
        &format!(
            "Dense meeting samples, also in {}
",
            path.display()
        ),
    );
    std::env::set_var(
        "WHISPER_SUMMARY_DROPPED_FILE",
        std::env::temp_dir().join("whisper-summary-dropped-dense.md"),
    );
    let notes_file = std::env::temp_dir().join("whisper-summary-notes-dense.md");
    let _ = std::fs::remove_file(&notes_file);
    std::env::set_var("WHISPER_SUMMARY_NOTES_FILE", &notes_file);
    with_model(|q, ctx| {
        let failed = gate(q, ctx, &mut out, &load_dense(), BAND, runs);
        assert!(failed.is_empty(), "{failed:#?}");
    });
}

/// d292: the dense meeting and the two take-back traps alone, `RUNS` runs each, to see a prompt fix before the full
/// run.
#[test]
fn take_back_quick_check_on_the_real_model() {
    let path = std::env::temp_dir().join("whisper-summary-samples-takeback.md");
    let mut out = File::create(&path).expect("the samples file");
    with_model(|q, ctx| {
        let mut failed = gate(q, ctx, &mut out, &load_takeback(), None, RUNS);
        failed.extend(gate(q, ctx, &mut out, &load_dense(), BAND, RUNS));
        assert!(failed.is_empty(), "{failed:#?}");
    });
}

/// The three sparse eval meetings alone, `RUNS` runs each (or `WHISPER_SPARSE_RUNS`; decision 151's
/// live pair runs one), under the same gate (no word band): to see them without the dense meeting's
/// hour.
#[test]
fn sparse_meetings_on_the_real_model() {
    let path = std::env::temp_dir().join("whisper-summary-samples-sparse.md");
    let mut out = File::create(&path).expect("the samples file");
    show(
        &mut out,
        &format!(
            "Sparse meeting samples, also in {}
",
            path.display()
        ),
    );
    let notes_file = std::env::temp_dir().join("whisper-summary-notes-sparse.md");
    let _ = std::fs::remove_file(&notes_file);
    std::env::set_var("WHISPER_SUMMARY_NOTES_FILE", &notes_file);
    with_model(|q, ctx| {
        let runs = std::env::var("WHISPER_SPARSE_RUNS")
            .ok()
            .and_then(|r| r.parse().ok())
            .unwrap_or(RUNS);
        let failed = gate(q, ctx, &mut out, &load(), None, runs);
        assert!(failed.is_empty(), "{failed:#?}");
    });
}
