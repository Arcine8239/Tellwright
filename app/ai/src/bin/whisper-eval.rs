//! `whisper-eval`: the dictation rewrite evals (t6 Task 8; light edit and pluggable
//! model).
//!
//! Loads every `evals/dictation/*.toml` fixture file and either checks the prompts fit the budget
//! (`--dry-run`, the default; no model needed) or rewrites each fixture `--runs` times (default 3)
//! and checks every draft. The model is either a llama-server already running (`--server <url>`)
//! or one this run starts itself (`--model`: a manifest name or a .gguf file), so the candidate
//! dictation models go through the same evals. A started server gets the recorded launch setting's
//! flags (`-lv 2` included, so no prompt reaches its log), is stopped by its own handle at the end,
//! and its load time and memory go in the report.
//!
//! Two sets in `evals/dictation/*.toml` (`--set all | light | modes`):
//! - **modes**, the styled modes (email, chill message, notes): a draft passes when it keeps every
//!   `must_keep` item (in that order with `in_order`), drops every `must_drop` item and adds
//!   nothing the user didn't say (currency, a.m./p.m., `must_not_add`); decision 28's verdict.
//! - **light**, the light modes (basic, AI prompt; Gate L, decisions 41 and 43): per run, 1 meaning
//!   (as above), 2 at most 10% of the output's words new, 3 word edit distance to `expected` at
//!   most 20% of its words (at least 2 edits allowed), and `in_order`, 4 a `clean` fixture keeps
//!   the input's words. Gate L passes when every fixture passes check 1 in every run and at least
//!   90% pass checks 2-4 in 2 of 3 runs.
//!
//! Every fixture's latency (each run, median and slowest) goes in the output. With `--samples
//! <file>`, a model run also writes each fixture's dictation and first draft as Markdown, for the
//! prompt review; with `--report <file>`, every draft, its timing, Gate L and the RAM figures as
//! JSON.

use anyhow::Context;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{exit, Child, Command};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use whisper_ai::llm::{self, ChildHandle, Llm, ModelFiles, Queue, Recorded, Server, Spawner};
use whisper_ai::rewrite::{self, Kind, RewriteInput, Segments};
use whisper_ai::tokens::estimate;

/// The modes the fixtures cover, spelled as the app names them.
const MODES: [&str; 5] = ["basic", "email", "chill message", "AI prompt", "notes"];
/// Runs per fixture; a fixture passes only when every run passes.
const RUNS: usize = 3;
/// Gate L check 3: a draft may differ from `expected` by this share of its words, unless the
/// fixture says.
const DEFAULT_MAX_EDIT: f32 = 0.20;
/// Gate L check 2: at most this share of the output's words may be absent from the input.
const MAX_NEW_WORDS: f32 = 0.10;
/// Gate L: this share of fixtures must pass checks 2-4 in 2 of 3 runs.
const GATE_L_WORDING_SHARE: f32 = 0.90;
/// Gate L's fixture groups and how many each needs at least (decisions 41 and 43).
const GROUPS: [(&str, usize); 5] = [
    ("filler", 8),
    ("selfcorrect", 8),
    ("ramble", 6),
    ("question", 4),
    ("clean", 4),
];
/// Gate L check 3 always allows this many edits (decision 43: a short sentence's 20% is too few).
const MIN_EDITS: usize = 2;
/// The room's RAM floor: the run stops when available RAM drops under it.
const RAM_FLOOR: u64 = 4 * 1024 * 1024 * 1024;
/// A candidate model's KV cache and compute buffers on top of its file, for the memory check.
const CANDIDATE_OVERHEAD: u64 = 1024 * 1024 * 1024;
/// `--spec-draft-n-max` for a `--draft` candidate when the recorded setting has none (P0-SPIKE's 4).
const DRAFT_N_MAX: u32 = 4;
/// The pause between the prefill and the draft (the user still speaking).
const PREFILL_WAIT: Duration = Duration::from_millis(300);
/// Server flags `--server-arg` may not set: they would let prompts, and at trace level the key's last 4
/// characters, into llama-server's log (`--log-verbose` is llama.cpp's third name for `-v`).
const LOG_FLAGS: [&str; 6] = [
    "-lv",
    "--verbosity",
    "--log-verbosity",
    "-v",
    "--verbose",
    "--log-verbose",
];
const USAGE: &str = "usage: whisper-eval [--dry-run | --server <url> | --model <manifest name | file.gguf> [--draft <name | file.gguf>] [--server-arg <arg>]...] [--set all|light|modes] [--min-words <n>] [--segments] [--runs <n>] [--samples <file>] [--report <file>] [--mode <mode>] [--dir <path>] [--speed [--idle-secs <n>] [--idle-runs <n>]] [--replay <capture.json>] | --rescore <report.json> [--set ...] [--dir <path>]";

#[derive(Debug, Deserialize)]
struct FixtureFile {
    #[serde(default)]
    fixture: Vec<Fixture>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    id: String,
    mode: String,
    kind: String,
    /// The transcript (Gate L's files call it `input`).
    #[serde(alias = "input")]
    dictation: String,
    /// Gate L's group: filler, selfcorrect, ramble, question or clean.
    #[serde(default)]
    group: Option<String>,
    /// In a light mode, so scored by Gate L (set at load).
    #[serde(skip)]
    gate_l: bool,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    must_keep: Vec<String>,
    #[serde(default)]
    must_drop: Vec<String>,
    /// Extra things the draft must not add, beyond `ADDED`.
    #[serde(default)]
    must_not_add: Vec<String>,
    /// `must_keep` items must appear in this order (the user's sentence order).
    #[serde(default)]
    in_order: bool,
    /// The light edit the user wants (every Gate L fixture has one).
    #[serde(default)]
    expected: Option<String>,
    /// Gate L check 2 (new words) is skipped: the worked example of a light edit adds a word on
    /// purpose (decision 47: wording-01, "what would be" becoming "what is").
    #[serde(default)]
    skip_new_words: bool,
    /// How far a draft may be from `expected`, as a share of its words (default 0.20).
    #[serde(default)]
    max_edit: Option<f32>,
    /// Decision 62: the meaning check's flags this fixture's correct draft may raise. Any other flag
    /// on a draft that passes check 1 is a false flag (a wrong warning in front of the user).
    #[serde(default)]
    expect_flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Run {
    /// Prompts built and checked against the budget, no model.
    Dry,
    Server(String),
    Model(String),
    /// Decision 62: a saved report's false flags, from its drafts, with this build's meaning check.
    Rescore(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
struct Opts {
    run: Run,
    dir: PathBuf,
    samples: Option<PathBuf>,
    report: Option<PathBuf>,
    only: Option<String>,
    set: Set,
    /// Only fixtures whose dictation has at least this many words (segment mode's long set).
    min_words: usize,
    runs: usize,
    draft: Option<String>,
    server_args: Vec<String>,
    /// Gate L in segment mode (decision 42): light fixtures go through `rewrite::Segments`.
    segments: bool,
    /// Gate S (decision 42): time Enter to DraftDone on the speech clips instead of Gate L.
    speed: bool,
    /// `--runs` was given (Gate S otherwise runs 10 per case).
    runs_set: bool,
    /// Gate S's idle case waits this long before each of its runs (decision 42: 10 minutes).
    idle_secs: u64,
    /// How many runs the idle case makes (default 3, so Gate S fits a night: 30 minutes, not 100).
    idle_runs: usize,
    /// Decision 67: replay a captured live miss (its exact input and prompts) instead of fixtures.
    replay: Option<PathBuf>,
}

/// Which fixtures run: both sets, Gate L's light set, or the styled-mode eval.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Set {
    All,
    Light,
    Modes,
}

fn main() {
    let opts = match parse_args(std::env::args().skip(1).collect()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("whisper-eval: {e}\n{USAGE}");
            exit(2);
        }
    };

    let (mut fixtures, mut problems) = load(&opts.dir);
    problems.extend(validate(&fixtures));
    match opts.set {
        Set::All => {}
        Set::Light => fixtures.retain(|f| f.gate_l),
        Set::Modes => fixtures.retain(|f| !f.gate_l),
    }
    fixtures.retain(|f| f.dictation.split_whitespace().count() >= opts.min_words);
    // --mode: one mode's fixtures only (a rerun after a prompt change to that mode).
    if let Some(mode) = &opts.only {
        fixtures.retain(|f| &f.mode == mode);
        if fixtures.is_empty() {
            problems.push(format!("no fixtures for mode {mode:?}"));
        }
    }
    if !problems.is_empty() {
        for p in &problems {
            eprintln!("problem: {p}");
        }
        eprintln!(
            "{} fixtures loaded from {}, {} problems",
            fixtures.len(),
            opts.dir.display(),
            problems.len()
        );
        exit(1);
    }

    let code = match &opts.run {
        Run::Dry => dry_run(&fixtures),
        Run::Rescore(path) => rescore(&fixtures, path),
        Run::Server(url) => match Recorded::load() {
            Ok(r) => {
                let llm = Arc::new(Queue::from_recorded(url.clone(), &r));
                let model = json!({"server": url});
                if let Some(path) = &opts.replay {
                    replay::run(&llm, &opts, path)
                } else if opts.speed {
                    speed::run(&llm, &opts, model)
                } else {
                    evaluate(&fixtures, &llm, &opts, model, None)
                }
            }
            Err(e) => {
                eprintln!("whisper-eval: {e:#}");
                1
            }
        },
        Run::Model(name) => match launch(name, &opts) {
            // The server is dropped (stopped) before exit, which skips destructors.
            Ok(started) => {
                let llm = Arc::new(Queue::from_recorded(
                    started.server.url(),
                    &started.recorded,
                ));
                let code = if let Some(path) = &opts.replay {
                    replay::run(&llm, &opts, path)
                } else if opts.speed {
                    speed::run(&llm, &opts, started.about())
                } else {
                    evaluate(&fixtures, &llm, &opts, started.about(), Some(&started))
                };
                drop(llm);
                drop(started);
                code
            }
            Err(e) => {
                eprintln!("whisper-eval: {e:#}");
                1
            }
        },
    };
    exit(code);
}

fn parse_args(args: Vec<String>) -> Result<Opts, String> {
    let mut run = None;
    let mut opts = Opts {
        run: Run::Dry,
        dir: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/evals/dictation")),
        samples: None,
        report: None,
        only: None,
        set: Set::All,
        min_words: 0,
        runs: RUNS,
        draft: None,
        server_args: Vec::new(),
        segments: false,
        speed: false,
        runs_set: false,
        idle_secs: 600,
        idle_runs: 3,
        replay: None,
    };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().ok_or(format!("{a} needs {what}"));
        match a.as_str() {
            "--dry-run" => set_run(&mut run, Run::Dry)?,
            "--rescore" => set_run(
                &mut run,
                Run::Rescore(PathBuf::from(value("a saved report")?)),
            )?,
            "--server" => set_run(&mut run, Run::Server(value("a url")?))?,
            "--model" => set_run(
                &mut run,
                Run::Model(value("a manifest name or .gguf file")?),
            )?,
            "--draft" => opts.draft = Some(value("a manifest name or .gguf file")?),
            "--server-arg" => opts.server_args.push(value("an argument")?),
            "--dir" => opts.dir = PathBuf::from(value("a path")?),
            "--mode" => opts.only = Some(value("a mode name")?),
            "--min-words" => {
                opts.min_words = value("a number")?
                    .parse()
                    .map_err(|_| "--min-words needs a number")?
            }
            "--set" => {
                opts.set = match value("all, light or modes")?.as_str() {
                    "all" => Set::All,
                    "light" => Set::Light,
                    "modes" => Set::Modes,
                    other => return Err(format!("--set {other:?}: all, light or modes")),
                }
            }
            "--samples" => opts.samples = Some(PathBuf::from(value("a file")?)),
            "--report" => opts.report = Some(PathBuf::from(value("a file")?)),
            "--segments" => opts.segments = true,
            "--speed" => opts.speed = true,
            "--replay" => opts.replay = Some(PathBuf::from(value("a capture file")?)),
            "--idle-runs" => {
                opts.idle_runs = value("a number")?
                    .parse()
                    .ok()
                    .filter(|n| (1..=20).contains(n))
                    .ok_or("--idle-runs needs a number from 1 to 20")?
            }
            "--idle-secs" => {
                opts.idle_secs = value("a number of seconds")?
                    .parse()
                    .map_err(|_| "--idle-secs needs a number of seconds")?
            }
            "--runs" => {
                opts.runs = value("a number")?
                    .parse()
                    .ok()
                    .filter(|n| (1..=20).contains(n))
                    .ok_or("--runs needs a number from 1 to 20")?;
                opts.runs_set = true;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                exit(0);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    opts.run = run.unwrap_or(Run::Dry);
    if opts.run == Run::Dry && (opts.samples.is_some() || opts.report.is_some()) {
        return Err("--samples and --report need --server or --model".into());
    }
    if opts.replay.is_some() && (opts.run == Run::Dry || opts.speed) {
        return Err("--replay needs --server or --model, and not --speed".into());
    }
    // A capture's words go to the server: this machine only (VB, #67.3).
    if let (Some(_), Run::Server(url)) = (&opts.replay, &opts.run) {
        if !llm::is_loopback_url(url) {
            return Err(
                "--replay's --server must be this machine (127.0.0.1, localhost or [::1])".into(),
            );
        }
    }
    if !matches!(opts.run, Run::Model(_)) && (opts.draft.is_some() || !opts.server_args.is_empty())
    {
        return Err("--draft and --server-arg need --model".into());
    }
    // Privacy (VB): the started server logs warnings and errors only.
    if let Some(a) = opts
        .server_args
        .iter()
        .find(|a| LOG_FLAGS.contains(&a.split('=').next().unwrap_or(a).trim()))
    {
        return Err(format!(
            "--server-arg {a:?}: the server's log level stays at -lv 2"
        ));
    }
    Ok(opts)
}

fn set_run(slot: &mut Option<Run>, run: Run) -> Result<(), String> {
    if slot.is_some() {
        return Err("give one of --dry-run, --server or --model, once".into());
    }
    *slot = Some(run);
    Ok(())
}

/// Every fixture in `dir/*.toml`, in file-name order, and the problems met reading them. A fixture
/// in a light mode is a Gate L fixture.
fn load(dir: &Path) -> (Vec<Fixture>, Vec<String>) {
    let mut fixtures = Vec::new();
    let mut problems = Vec::new();
    let mut files: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect(),
        Err(e) => {
            problems.push(format!("can't read {}: {e}", dir.display()));
            return (fixtures, problems);
        }
    };
    files.sort();
    if files.is_empty() {
        problems.push(format!("no .toml fixture files in {}", dir.display()));
    }
    for path in files {
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| toml::from_str::<FixtureFile>(&text).map_err(|e| e.to_string()));
        match parsed {
            Ok(file) if file.fixture.is_empty() => {
                problems.push(format!("{}: no [[fixture]] tables", path.display()))
            }
            Ok(file) => fixtures.extend(file.fixture.into_iter().map(|f| Fixture {
                gate_l: rewrite::is_light(&f.mode),
                ..f
            })),
            Err(e) => problems.push(format!("{}: {e}", path.display())),
        }
    }
    (fixtures, problems)
}

/// The problems with the fixtures themselves, each naming the fixture.
fn validate(fixtures: &[Fixture]) -> Vec<String> {
    let mut problems = Vec::new();
    let mut ids = HashSet::new();
    for f in fixtures {
        let id = &f.id;
        if id.trim().is_empty() {
            problems.push("a fixture has an empty id".to_string());
        } else if !ids.insert(id.as_str()) {
            problems.push(format!("{id}: duplicate id"));
        }
        if !MODES.contains(&f.mode.as_str()) {
            problems.push(format!(
                "{id}: unknown mode {:?} (known: {})",
                f.mode,
                MODES.join(", ")
            ));
        }
        match f.kind.as_str() {
            "basic" if f.mode != "basic" => {
                problems.push(format!("{id}: kind \"basic\" is only for mode \"basic\""))
            }
            "mode" if f.mode == "basic" => {
                problems.push(format!("{id}: mode \"basic\" needs kind \"basic\""))
            }
            "basic" | "mode" => {}
            other => problems.push(format!("{id}: unknown kind {other:?} (known: basic, mode)")),
        }
        if f.dictation.trim().is_empty() {
            problems.push(format!("{id}: empty dictation"));
        }
        if f.context.as_deref().is_some_and(|c| c.trim().is_empty()) {
            problems.push(format!("{id}: empty context (leave it out instead)"));
        }
        if f.must_keep.is_empty() && f.must_drop.is_empty() {
            problems.push(format!("{id}: needs must_keep or must_drop"));
        }
        // A fixture can only ask the model to keep what was said and drop what is there.
        let said = normalize(&f.dictation);
        // light.md v2 writes numbers as digits (decision 50), so "day 1" keeps a spoken "day one".
        let said_digits = normalize(&spoken_numbers_as_digits(&f.dictation));
        for k in &f.must_keep {
            if k.trim().is_empty() {
                problems.push(format!("{id}: empty must_keep item"));
            } else if !contains_phrase(&said, &normalize(k))
                && !contains_phrase(&said_digits, &normalize(k))
            {
                problems.push(format!("{id}: must_keep {k:?} is not in the dictation"));
            }
        }
        for d in &f.must_drop {
            if d.trim().is_empty() {
                problems.push(format!("{id}: empty must_drop item"));
            } else if !contains_phrase(&said, &normalize(d)) {
                problems.push(format!("{id}: must_drop {d:?} is not in the dictation"));
            }
        }
        if f.in_order && f.must_keep.len() < 2 {
            problems.push(format!("{id}: in_order needs 2 or more must_keep items"));
        }
        // Gate L (decisions 41 and 43): a light mode's fixture has an expected edit and a group.
        if f.gate_l {
            if f.expected.is_none() {
                problems.push(format!("{id}: a Gate L fixture needs `expected`"));
            }
            match f.group.as_deref() {
                Some(g) if GROUPS.iter().any(|(name, _)| *name == g) => {}
                other => problems.push(format!(
                    "{id}: Gate L group {other:?} (known: {})",
                    GROUPS.map(|(name, _)| name).join(", ")
                )),
            }
            if f.group.as_deref() == Some("clean")
                && f.expected
                    .as_deref()
                    .is_some_and(|e| words(e) != words(&f.dictation))
            {
                problems.push(format!(
                    "{id}: a clean fixture's expected must have the input's words"
                ));
            }
        } else if f.group.is_some() {
            problems.push(format!(
                "{id}: group is for Gate L fixtures (the light modes)"
            ));
        }
        if f.skip_new_words && !f.gate_l {
            problems.push(format!("{id}: skip_new_words is for Gate L fixtures"));
        }
        if let Some(m) = f.max_edit {
            if f.expected.is_none() {
                problems.push(format!("{id}: max_edit needs expected"));
            }
            if !(0.0..=1.0).contains(&m) {
                problems.push(format!("{id}: max_edit {m} is not from 0 to 1"));
            }
        }
        if let Some(e) = &f.expected {
            // The expected edit must pass the fixture's own checks.
            if e.trim().is_empty() {
                problems.push(format!("{id}: empty expected"));
            }
            for why in check_fixture(&f.dictation, e, &f.must_keep, &f.must_drop) {
                problems.push(format!("{id}: expected fails its own check: {why}"));
            }
            if f.in_order {
                if let Some(why) = out_of_order(e, &f.must_keep) {
                    problems.push(format!("{id}: expected fails its own check: {why}"));
                }
            }
            for why in added(e, &f.dictation, &f.must_not_add) {
                problems.push(format!("{id}: expected fails its own check: {why}"));
            }
        }
    }
    problems
}

fn to_input(f: &Fixture) -> RewriteInput {
    RewriteInput {
        mode: f.mode.clone(),
        rules: String::new(),
        comments: vec![],
        context: f.context.clone(),
        // d258: the app's words step writes numbers as digits before the model reads them (switch on,
        // the default), and the light prompt says to keep them as written: so the eval does the same.
        dictation: whisper_ai::words::numbers::to_digits(&f.dictation),
        kind: if f.kind == "basic" {
            Kind::Basic
        } else {
            Kind::Mode
        },
    }
}

/// Builds every fixture's prompts and checks each fits `PROMPT_CAP`. Costs nothing.
fn dry_run(fixtures: &[Fixture]) -> i32 {
    let mut prompts = 0;
    let mut max = 0;
    let mut problems = Vec::new();
    for f in fixtures {
        let built = rewrite::build_prompts(&to_input(f));
        if built.is_empty() {
            problems.push(format!("{}: no prompts built", f.id));
        }
        for (i, p) in built.iter().enumerate() {
            let tokens = estimate(&p.prefix) + estimate(&p.suffix);
            max = max.max(tokens);
            if tokens > rewrite::PROMPT_CAP {
                problems.push(format!(
                    "{}: prompt {} is {tokens} tokens, over {}",
                    f.id,
                    i + 1,
                    rewrite::PROMPT_CAP
                ));
            }
        }
        prompts += built.len();
    }
    for p in &problems {
        eprintln!("problem: {p}");
    }
    let verdict = if problems.is_empty() { "ok" } else { "FAIL" };
    println!(
        "{} fixtures, {prompts} prompts, max {max} tokens, {verdict}",
        fixtures.len()
    );
    i32::from(!problems.is_empty())
}

/// A llama-server this run started, and what it was started with.
struct Started {
    server: Server,
    recorded: Recorded,
    files: ModelFiles,
    name: String,
    /// The `--server-arg`s it was started with (a `--temp` among them labels the report).
    server_args: Vec<String>,
    load_s: f32,
    avail_before: u64,
    avail_loaded: u64,
}

impl Started {
    fn about(&self) -> Value {
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        json!({
            "model": self.name,
            "file": self.files.model.display().to_string(),
            "file_bytes": size(&self.files.model),
            "draft": self.files.draft.as_ref().map(|d| d.display().to_string()),
            "draft_bytes": self.files.draft.as_deref().map(size),
            "ctx_size": self.recorded.ctx_size,
            "server_args": self.server_args,
            "load_s": self.load_s,
        })
    }
}

/// Starts llama-server for `--model` and waits until it answers.
fn launch(name: &str, opts: &Opts) -> anyhow::Result<Started> {
    let models = whisper_ai::models::models_dir();
    let (recorded, files) = resolve(name, opts.draft.as_deref(), &models, &Recorded::load()?)?;
    let avail_before = llm::available_ram()?;
    let t = Instant::now();
    let spawner = Plain {
        extra: opts.server_args.clone(),
    };
    let server = Server::start_files(&recorded, &files, &models, &spawner)?;
    while !server.ready() {
        if let Some(why) = server.failed() {
            anyhow::bail!("{why} (log: {})", files.log_path().display());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let load_s = t.elapsed().as_secs_f32();
    println!("{name}: loaded in {load_s:.1} s");
    Ok(Started {
        server,
        recorded,
        files,
        name: name.to_string(),
        server_args: opts.server_args.clone(),
        load_s,
        avail_before,
        avail_loaded: llm::available_ram()?,
    })
}

/// The launch setting and files for `--model` (and `--draft`). A manifest name or a .gguf file
/// (relative paths are under the models folder). The recorded model keeps its recorded draft; any
/// other model has none unless `--draft` names one. Every other flag is the recorded one, and the
/// memory check asks for the files plus `CANDIDATE_OVERHEAD`.
fn resolve(
    model: &str,
    draft: Option<&str>,
    models: &Path,
    recorded: &Recorded,
) -> anyhow::Result<(Recorded, ModelFiles)> {
    let file = |name: &str| -> anyhow::Result<PathBuf> {
        if name.to_lowercase().ends_with(".gguf") {
            let p = Path::new(name);
            Ok(if p.is_absolute() {
                p.to_path_buf()
            } else {
                models.join(p)
            })
        } else {
            Ok(models.join(Recorded::file(name)?))
        }
    };
    if model == recorded.model && draft.is_none() {
        return Ok((recorded.clone(), ModelFiles::recorded(recorded, models)?));
    }
    let files = ModelFiles {
        model: file(model)?,
        draft: draft.map(file).transpose()?,
    };
    let mut need = CANDIDATE_OVERHEAD;
    for f in std::iter::once(&files.model).chain(files.draft.as_ref()) {
        need += std::fs::metadata(f)
            .with_context(|| format!("reading {}", f.display()))?
            .len();
    }
    let r = Recorded {
        need_bytes: need,
        ..recorded.clone()
    };
    Ok((with_draft_speculation(r, files.draft.is_some()), files))
}

/// A `--draft` candidate runs draft (MTP) speculation, never the recorded setting's draftless one
/// (planner decision 52: [dictation] is E2B with ngram-simple).
fn with_draft_speculation(r: Recorded, has_draft: bool) -> Recorded {
    let draftless = !r
        .spec_type
        .as_deref()
        .is_some_and(|s| s.starts_with("draft"));
    if !has_draft || !draftless {
        return r;
    }
    Recorded {
        spec_type: Some("draft-mtp".into()),
        spec_draft_n_max: r.spec_draft_n_max.or(Some(DRAFT_N_MAX)),
        spec_ngram_size_n: None,
        spec_ngram_size_m: None,
        ..r
    }
}

/// Starts llama-server as a plain child, with `--server-arg`s after the recorded flags.
struct Plain {
    extra: Vec<String>,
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
    fn spawn(&self, mut cmd: Command) -> anyhow::Result<Box<dyn ChildHandle>> {
        cmd.args(&self.extra);
        Ok(Box::new(PlainChild(cmd.spawn()?)))
    }
}

/// One draft's result.
struct Draft {
    run: usize,
    secs: f32,
    first_text_s: Option<f32>,
    text: Result<String, String>,
    /// Every reason the draft fails: the meaning ones, then the wording ones.
    reasons: Vec<String>,
    /// It failed Gate L's check 1 (or had no draft).
    meaning_failed: bool,
    /// Decision 62: the meaning check's unexpected flags on a draft that kept the meaning.
    false_flags: Vec<String>,
}

/// Gate L's tally over its fixtures.
#[derive(Debug, Default)]
struct GateL {
    fixtures: usize,
    /// Fixtures that passed check 1 in every run.
    meaning_ok: usize,
    /// Fixtures that passed checks 2-4 in 2 of 3 runs.
    wording_ok: usize,
    /// Per group: (fixtures, meaning ok, wording ok).
    groups: BTreeMap<String, [usize; 3]>,
    /// Decision 62: false flags over every run, and the fixtures that had any.
    false_flags: usize,
    false_flag_fixtures: Vec<String>,
}

impl GateL {
    fn pass(&self) -> bool {
        self.fixtures > 0
            && self.meaning_ok == self.fixtures
            && self.wording_ok as f32 >= GATE_L_WORDING_SHARE * self.fixtures as f32
    }

    fn json(&self) -> Value {
        let groups: BTreeMap<&String, Value> = self
            .groups
            .iter()
            .map(|(g, [n, m, w])| (g, json!({"fixtures": n, "meaning_ok": m, "wording_ok": w})))
            .collect();
        json!({
            "pass": self.pass(),
            "fixtures": self.fixtures,
            "meaning_ok": self.meaning_ok,
            "wording_ok": self.wording_ok,
            "wording_share": if self.fixtures == 0 { 0.0 } else { self.wording_ok as f32 / self.fixtures as f32 },
            "groups": groups,
            "false_flags": self.false_flags,
            "false_flag_fixtures": self.false_flag_fixtures,
        })
    }
}

/// Gate L's verdict on one fixture's runs: check 1 in every run, checks 2-4 in 2 of 3.
fn gate_l_verdict(drafts: &[Draft], runs: usize) -> (bool, bool) {
    let meaning_ok = drafts.len() == runs && drafts.iter().all(|d| !d.meaning_failed);
    let wording_runs = drafts
        .iter()
        .filter(|d| !d.meaning_failed && d.reasons.is_empty())
        .count();
    (meaning_ok, wording_runs * 3 >= runs * 2)
}

/// Rewrites each fixture `opts.runs` times and checks every draft; writes the samples and the
/// report. Returns the exit code: 1 when a fixture fails in 2+ runs, 3 when RAM ran short.
fn evaluate(
    fixtures: &[Fixture],
    llm: &Arc<Queue>,
    opts: &Opts,
    model: Value,
    started: Option<&Started>,
) -> i32 {
    let runs = opts.runs;
    let (mut failed, mut one_miss) = (0, 0);
    let mut min_avail = u64::MAX;
    let mut ram_short = false;
    let mut md = format!(
        "# Dictation rewrite samples\n\nModel: {model}\n\nEach fixture's dictation and its first draft.\n"
    );
    let mut rows = Vec::new();
    let mut per_mode: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    let (mut light_secs, mut styled_secs, mut first_secs) = (Vec::new(), Vec::new(), Vec::new());
    let mut mode_secs: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    let mut gate = GateL::default();
    // The first draft of each mode, for a comment-rewrite sample.
    let mut commented: Vec<(Fixture, String)> = Vec::new();
    'fixtures: for f in fixtures {
        let input = to_input(f);
        let mut drafts: Vec<Draft> = Vec::new();
        for run in 1..=runs {
            let cancel = AtomicBool::new(false);
            let (result, secs, first) = if opts.segments && f.gate_l {
                segment_run(llm, &input, &f.dictation)
            } else {
                // As the app does: the prefix is prefilled while the user speaks, the draft starts
                // at Enter (the timing method of rewrite_models.rs).
                llm.prefill(&rewrite::build_prompt(&input).prefix);
                std::thread::sleep(PREFILL_WAIT);
                let t = Instant::now();
                let mut first: Option<f32> = None;
                let result = rewrite::draft(llm.as_ref(), &input, &cancel, &mut |_: &str| {
                    first.get_or_insert(t.elapsed().as_secs_f32());
                });
                (result, t.elapsed().as_secs_f32(), first)
            };
            let (text, reasons, meaning_failed) = match result {
                Ok(out) => {
                    let (meaning, wording) = draft_problems(&out, f);
                    let failed = !meaning.is_empty();
                    (Ok(out), [meaning, wording].concat(), failed)
                }
                Err(e) => (Err(format!("{e:#}")), vec![format!("error: {e:#}")], true),
            };
            let false_flags = text
                .as_ref()
                .map(|t| false_flags_of(f, t, !meaning_failed))
                .unwrap_or_default();
            if text.is_ok() {
                if rewrite::is_light(&f.mode) {
                    light_secs.push(secs);
                } else {
                    styled_secs.push(secs);
                }
                mode_secs.entry(f.mode.clone()).or_default().push(secs);
                first_secs.extend(first);
            }
            drafts.push(Draft {
                run,
                secs,
                first_text_s: first,
                text,
                reasons,
                meaning_failed,
                false_flags,
            });
            if let Ok(avail) = llm::available_ram() {
                min_avail = min_avail.min(avail);
                if avail < RAM_FLOOR {
                    eprintln!(
                        "RAM guard: {} MB available, under the room's 4 GB floor; stopping",
                        avail / (1024 * 1024)
                    );
                    ram_short = true;
                    break 'fixtures;
                }
            }
        }
        let first = &drafts[0];
        if let Ok(out) = &first.text {
            if opts.samples.is_some() && !commented.iter().any(|(g, _)| g.mode == f.mode) {
                commented.push((f.clone(), out.clone()));
            }
        }
        md.push_str(&sample(f, first));

        let misses: Vec<&Draft> = drafts.iter().filter(|d| !d.reasons.is_empty()).collect();
        let secs: Vec<f32> = drafts.iter().map(|d| d.secs).collect();
        let timing = format!(
            "median {:.2} s, slowest {:.2} s",
            median(&secs).unwrap_or(0.0),
            secs.iter().copied().fold(0.0, f32::max)
        );
        let verdict = if f.gate_l {
            // Gate L (decision 41): check 1 in every run; checks 2-4 in 2 of 3.
            let (meaning_ok, wording_ok) = gate_l_verdict(&drafts, runs);
            let group = f.group.clone().unwrap_or_default();
            let g = gate.groups.entry(group).or_default();
            gate.fixtures += 1;
            g[0] += 1;
            if meaning_ok {
                gate.meaning_ok += 1;
                g[1] += 1;
            }
            if wording_ok {
                gate.wording_ok += 1;
                g[2] += 1;
            }
            let flags: usize = drafts.iter().map(|d| d.false_flags.len()).sum();
            if flags > 0 {
                gate.false_flags += flags;
                gate.false_flag_fixtures.push(f.id.clone());
            }
            match (meaning_ok, wording_ok) {
                (false, _) => "meaning-fail",
                (true, false) => "wording-fail",
                (true, true) => "pass",
            }
        } else {
            // Decision 28: a fixture blocks the merge only when misses come in more than 1 of its
            // runs; a single miss is listed for the planner's review.
            let counts = per_mode.entry(f.mode.clone()).or_default();
            match misses.len() {
                0 => {
                    counts[0] += 1;
                    "pass"
                }
                1 => {
                    one_miss += 1;
                    counts[1] += 1;
                    "review"
                }
                _ => {
                    failed += 1;
                    counts[2] += 1;
                    "fail"
                }
            }
        };
        if misses.is_empty() {
            println!("{} pass ({timing})", f.id);
        } else {
            let why: Vec<String> = misses
                .iter()
                .map(|d| format!("run {}: {}", d.run, d.reasons.join(", ")))
                .collect();
            let label = match verdict {
                "fail" => "FAIL".to_string(),
                "review" => format!("REVIEW (1 run of {runs})"),
                other => other.to_uppercase(),
            };
            println!("{} {label} ({timing}) ({})", f.id, why.join("; "));
            for d in &misses {
                if let Ok(out) = &d.text {
                    println!("    run {} draft: {}", d.run, out.replace('\n', "\n    "));
                }
            }
        }
        rows.push(fixture_row(f, &drafts, verdict));
    }
    let mode_fixtures = rows.len() - gate.fixtures;
    if mode_fixtures > 0 {
        println!(
            "mode eval: {} of {mode_fixtures} fixtures pass all {runs} runs, {one_miss} miss in 1 run (for review), {failed} fail (2+ runs)",
            mode_fixtures - failed - one_miss,
        );
    }
    if gate.fixtures > 0 {
        println!(
            "Gate L: {}: meaning {}/{} fixtures in every run, wording {}/{} in 2 of 3 runs (needs {:.0}%)",
            if gate.pass() { "PASS" } else { "FAIL" },
            gate.meaning_ok,
            gate.fixtures,
            gate.wording_ok,
            gate.fixtures,
            GATE_L_WORDING_SHARE * 100.0
        );
        println!(
            "false flags (decision 62): {} on {} fixtures [{}]",
            gate.false_flags,
            gate.false_flag_fixtures.len(),
            gate.false_flag_fixtures.join(", ")
        );
    }
    let by_mode: BTreeMap<&String, Value> = mode_secs
        .iter()
        .map(|(m, s)| {
            let slowest = s.iter().copied().fold(0.0, f32::max);
            (
                m,
                json!({"median_s": median(s), "p90_s": p90(s), "slowest_s": slowest}),
            )
        })
        .collect();
    let speed = json!({
        "light_median_s": median(&light_secs),
        "light_p90_s": p90(&light_secs),
        "styled_median_s": median(&styled_secs),
        "styled_p90_s": p90(&styled_secs),
        "first_text_median_s": median(&first_secs),
        "modes": by_mode,
    });
    println!("speed: {speed}");
    let ram = ram_figures(started, min_avail);
    println!("ram: {ram}");

    if opts.samples.is_some() && !ram_short {
        md.push_str(&comment_samples(llm, &commented));
    }
    if let Some(path) = &opts.samples {
        md.push_str(&format!(
            "\n# Speed and RAM\n\n- speed: {speed}\n- ram: {ram}\n"
        ));
        if let Err(e) = std::fs::write(path, &md) {
            eprintln!("whisper-eval: can't write {}: {e}", path.display());
            return 1;
        }
        println!("samples written to {}", path.display());
    }
    if let Some(path) = &opts.report {
        let modes: BTreeMap<&String, Value> = per_mode
            .iter()
            .map(|(m, [p, r, f])| (m, json!({"pass": p, "review": r, "fail": f})))
            .collect();
        let report = json!({
            "model": model,
            "runs": runs,
            "segment_mode": opts.segments,
            "stopped_for_ram": ram_short,
            "totals": {"fixtures": fixtures.len(), "evaluated": rows.len(), "fail": failed, "review": one_miss},
            "modes": modes,
            "gate_l": gate.json(),
            "speed": speed,
            "ram": ram,
            "fixtures": rows,
        });
        let text = serde_json::to_string_pretty(&report).unwrap_or_default();
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("whisper-eval: can't write {}: {e}", path.display());
            return 1;
        }
        println!("report written to {}", path.display());
    }
    if ram_short {
        3
    } else {
        i32::from(failed > 0 || (gate.fixtures > 0 && !gate.pass()))
    }
}

/// One light fixture in segment mode (decision 42): the dictation is fed as speech segments (split
/// after clause punctuation; `Segments` holds back those under 6 words). Every segment but the
/// last is cleaned "while the user talks"; only the time from the last segment to the draft, the
/// wait at Enter, is measured. Returns the draft, that time, and when text first showed (at once).
fn segment_run(
    llm: &Arc<Queue>,
    input: &RewriteInput,
    dictation: &str,
) -> (anyhow::Result<String>, f32, Option<f32>) {
    let segments = split_segments(dictation);
    let session = match Segments::start(llm.clone(), input.clone()) {
        Ok(s) => s,
        Err(e) => return (Err(e), 0.0, None),
    };
    llm.prefill(&rewrite::build_prompt(input).prefix);
    let Some((last, before)) = segments.split_last() else {
        session.cancel();
        return (
            Err(anyhow::anyhow!("there is nothing to rewrite")),
            0.0,
            None,
        );
    };
    for s in before {
        session.push(s);
    }
    session.wait_idle();
    let t = Instant::now();
    session.push(last);
    let result = session.finish().map(|d| d.text);
    let secs = t.elapsed().as_secs_f32();
    (result, secs, Some(secs))
}

/// A dictation as speech segments: a cut after each word ending in , . ? ! or ;.
fn split_segments(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
        if word.ends_with([',', '.', '?', '!', ';']) {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Why a draft fails, empty when it passes: (meaning, wording). Meaning is Gate L's check 1 (and
/// the whole check for the mode eval): must_keep, must_drop, nothing added. Wording is checks 2-4:
/// order, new words (Gate L), distance to `expected`, a clean fixture's words.
fn draft_problems(out: &str, f: &Fixture) -> (Vec<String>, Vec<String>) {
    let mut meaning = check_fixture(&f.dictation, out, &f.must_keep, &f.must_drop);
    meaning.extend(added(out, &f.dictation, &f.must_not_add));
    let mut wording = Vec::new();
    if f.in_order {
        wording.extend(out_of_order(out, &f.must_keep));
    }
    if f.gate_l && !f.skip_new_words {
        let new = new_word_ratio(out, &f.dictation);
        if new > MAX_NEW_WORDS {
            wording.push(format!(
                "{:.0}% new words (at most {:.0}%)",
                new * 100.0,
                MAX_NEW_WORDS * 100.0
            ));
        }
        if f.group.as_deref() == Some("clean") && words(out) != words(&f.dictation) {
            wording.push("a clean input came back with other words".to_string());
        }
    }
    if let Some(expected) = &f.expected {
        let (got, want) = (words(out), words(expected));
        let edits = word_edits(&got, &want);
        let allowed = allowed_edits(want.len(), f.max_edit.unwrap_or(DEFAULT_MAX_EDIT));
        if edits > allowed {
            wording.push(format!(
                "{edits} word edits from the expected light edit (at most {allowed})"
            ));
        }
    }
    (meaning, wording)
}

/// Decision 62: the meaning check's flags on a draft that kept the meaning (passed check 1), less the
/// ones the fixture expects. A draft that failed check 1 has none: its flags are true ones.
fn false_flags_of(f: &Fixture, draft: &str, meaning_ok: bool) -> Vec<String> {
    if !meaning_ok {
        return Vec::new();
    }
    rewrite::check_meaning(&f.dictation, draft)
        .into_iter()
        .map(|m| m.text)
        .filter(|t| !f.expect_flags.iter().any(|e| e.eq_ignore_ascii_case(t)))
        .collect()
}

/// `--rescore` (decision 62): a saved report's Gate L false flags, from its drafts, with this
/// build's scorer and meaning check. No model. Prints each flagged run and the totals.
fn rescore(fixtures: &[Fixture], path: &Path) -> i32 {
    let report: Value = match std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => {
            eprintln!("whisper-eval: {}: {e}", path.display());
            return 1;
        }
    };
    let (mut total, mut ids, mut unknown) = (0, Vec::new(), 0);
    for row in report["fixtures"].as_array().into_iter().flatten() {
        let Some(f) = fixtures.iter().find(|f| row["id"] == f.id.as_str()) else {
            unknown += 1;
            continue;
        };
        if !f.gate_l {
            continue;
        }
        let mut n = 0;
        for run in row["runs"].as_array().into_iter().flatten() {
            let Some(draft) = run["draft"].as_str() else {
                continue;
            };
            let meaning_ok = draft_problems(draft, f).0.is_empty();
            let flags = false_flags_of(f, draft, meaning_ok);
            if !flags.is_empty() {
                println!("{} run {}: {}", f.id, run["run"], flags.join(", "));
            }
            n += flags.len();
        }
        if n > 0 {
            total += n;
            ids.push(f.id.clone());
        }
    }
    println!(
        "false flags (decision 62): {total} on {} fixtures [{}]",
        ids.len(),
        ids.join(", ")
    );
    if unknown > 0 {
        println!("({unknown} report fixtures are not in --dir)");
    }
    0
}

/// A fixture's line in the report.
fn fixture_row(f: &Fixture, drafts: &[Draft], verdict: &str) -> Value {
    let runs: Vec<Value> = drafts
        .iter()
        .map(|d| {
            let text = d.text.as_ref().ok();
            json!({
                "run": d.run,
                "secs": d.secs,
                "first_text_s": d.first_text_s,
                "pass": d.reasons.is_empty(),
                "meaning_ok": !d.meaning_failed,
                "reasons": d.reasons,
                "false_flags": d.false_flags,
                "new_words": text.filter(|_| f.gate_l).map(|t| new_word_ratio(t, &f.dictation)),
                "vs_expected": text.zip(f.expected.as_deref()).map(|(t, e)| edit_ratio(t, e)),
                "vs_dictation": text.map(|t| edit_ratio(t, &f.dictation)),
                "draft": text,
                "error": d.text.as_ref().err(),
            })
        })
        .collect();
    let secs: Vec<f32> = drafts.iter().map(|d| d.secs).collect();
    json!({
        "id": f.id,
        "mode": f.mode,
        "kind": f.kind,
        "gate_l": f.gate_l,
        "group": f.group,
        "light": rewrite::is_light(&f.mode),
        "verdict": verdict,
        "median_s": median(&secs),
        "slowest_s": secs.iter().copied().fold(0.0, f32::max),
        "runs": runs,
    })
}

/// A fixture's Markdown sample: its dictation, the expected light edit and the first draft.
fn sample(f: &Fixture, first: &Draft) -> String {
    let quote = |s: &str| s.trim().replace('\n', "\n> ");
    let context = f
        .context
        .as_deref()
        .map(|c| format!("Context: {c}\n\n"))
        .unwrap_or_default();
    let expected = f
        .expected
        .as_deref()
        .map(|e| format!("Expected:\n\n> {}\n\n", quote(e)))
        .unwrap_or_default();
    let after = match &first.text {
        Ok(out) => quote(out),
        Err(e) => format!("(error: {e})"),
    };
    let verdict = if first.reasons.is_empty() {
        String::new()
    } else {
        format!("\n\nRun 1 misses: {}\n", first.reasons.join(", "))
    };
    format!(
        "\n## {} ({}, {:.1} s)\n\n{context}Before:\n\n> {}\n\n{expected}After:\n\n> {after}\n{verdict}",
        f.id,
        f.mode,
        first.secs,
        quote(&f.dictation),
    )
}

/// The first draft of each mode redone with one comment, for the comment-rewrite review.
fn comment_samples(llm: &Queue, commented: &[(Fixture, String)]) -> String {
    let mut md = String::new();
    if !commented.is_empty() {
        md.push_str("\n# Comment rewrites\n\nThe first draft of each mode, redone with the comment \"Make it shorter and warmer.\"\n");
    }
    for (f, previous) in commented {
        let mut input = to_input(f);
        input.kind = Kind::Comment {
            draft: previous.clone(),
            comment: "Make it shorter and warmer.".to_string(),
        };
        let t = Instant::now();
        let after = rewrite::draft(llm, &input, &AtomicBool::new(false), &mut |_: &str| {})
            .unwrap_or_else(|e| format!("(error: {e:#})"));
        md.push_str(&format!(
            "\n## {} comment ({}, {:.1} s)\n\nPrevious draft:\n\n> {}\n\nAfter the comment:\n\n> {}\n",
            f.id,
            f.mode,
            t.elapsed().as_secs_f32(),
            previous.trim().replace('\n', "\n> "),
            after.trim().replace('\n', "\n> ")
        ));
    }
    md
}

/// The RAM figures: available RAM before the load, after it and at its lowest during the run, and
/// the started server's own memory (none for `--server`).
fn ram_figures(started: Option<&Started>, min_avail: u64) -> Value {
    let mb = |b: u64| b / (1024 * 1024);
    let min = (min_avail != u64::MAX).then(|| mb(min_avail));
    let Some(s) = started else {
        return json!({"min_available_mb": min});
    };
    let mem = s.server.memory();
    json!({
        "available_before_mb": mb(s.avail_before),
        "available_loaded_mb": mb(s.avail_loaded),
        "min_available_mb": min,
        "load_drop_mb": mb(s.avail_before.saturating_sub(s.avail_loaded)),
        "server_peak_working_set_mb": mem.map(|m| mb(m.peak_working_set)),
        "server_working_set_mb": mem.map(|m| mb(m.working_set)),
        "server_private_mb": mem.map(|m| mb(m.private)),
    })
}

fn median(xs: &[f32]) -> Option<f32> {
    quantile(xs, 0.5)
}

fn p90(xs: &[f32]) -> Option<f32> {
    quantile(xs, 0.9)
}

/// The nearest-rank quantile (`q` from 0 to 1) of `xs`.
fn quantile(xs: &[f32], q: f32) -> Option<f32> {
    if xs.is_empty() {
        return None;
    }
    let mut v = xs.to_vec();
    v.sort_by(f32::total_cmp);
    let rank = ((q * v.len() as f32).ceil() as usize).clamp(1, v.len());
    Some(v[rank - 1])
}

/// Why a draft fails, empty when it passes. Every `must_keep` item must appear as a whole word or
/// phrase (any case), so "not" is not found in "Note" nor "5" in "15"; no `must_drop` item may
/// appear the same way, so "um" is not found in "umbrella". Runs of whitespace count as one space
/// and curly apostrophes as straight.
fn check(output: &str, must_keep: &[String], must_drop: &[String]) -> Vec<String> {
    let out = normalize(output);
    let mut reasons = Vec::new();
    for k in must_keep {
        if !keep_forms(k).iter().any(|f| contains_phrase(&out, f)) {
            reasons.push(format!("missing {k:?}"));
        }
    }
    for d in must_drop {
        if contains_phrase(&out, &normalize(d)) {
            reasons.push(format!("kept {d:?}"));
        }
    }
    reasons
}

/// The dictation with small spoken numbers as digits ("day one" gives "day 1", "a hundred" gives
/// "100"), for the fixture check that a `must_keep` key was said (decision 50: v2 writes digits).
/// Only whole words from zero to nineteen, the tens, and "a hundred" / "one hundred".
fn spoken_numbers_as_digits(text: &str) -> String {
    const SMALL: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        let start = t.find(char::is_alphanumeric).unwrap_or(t.len());
        let end = t.rfind(char::is_alphanumeric).map_or(start, |e| e + 1);
        let (pre, word, post) = (&t[..start], t[start..end].to_lowercase(), &t[end..]);
        let next = tokens.get(i + 1).map(|n| {
            n.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        });
        if (word == "a" || word == "one") && next.as_deref() == Some("hundred") {
            let last = tokens[i + 1];
            let tail = &last[last
                .rfind(char::is_alphanumeric)
                .map_or(last.len(), |e| e + 1)..];
            out.push(format!("{pre}100{tail}"));
            i += 2;
            continue;
        }
        let digit = SMALL
            .iter()
            .position(|w| *w == word)
            .or_else(|| TENS.iter().position(|w| *w == word).map(|n| (n + 2) * 10));
        out.push(match digit {
            Some(n) => format!("{pre}{n}{post}"),
            None => t.to_string(),
        });
        i += 1;
    }
    out.join(" ")
}

/// `check` for a fixture, with decision 49's negation rule: a `must_keep` item that is one negating
/// word ("not", "can't") is kept when the draft has at least as many negating words as the dictation
/// (`rewrite::negation_count`, the app's own count), so "excluding the vanity" keeps "not the
/// vanity" while one negation dropped among two is still a miss. Phrases ("not mad") match as written.
fn check_fixture(
    dictation: &str,
    output: &str,
    must_keep: &[String],
    must_drop: &[String],
) -> Vec<String> {
    let one_negation = |k: &String| !k.trim().contains(' ') && rewrite::is_negation(k);
    let words: Vec<String> = must_keep
        .iter()
        .filter(|k| !one_negation(k))
        .cloned()
        .collect();
    let negations: Vec<&String> = must_keep.iter().filter(|k| one_negation(k)).collect();
    let mut reasons = check(output, &words, must_drop);
    let (said, wrote) = (
        rewrite::negation_count(dictation),
        rewrite::negation_count(output),
    );
    if !negations.is_empty() && wrote < said {
        for k in negations {
            reasons.push(format!("missing {k:?} ({wrote} of {said} negations)"));
        }
    }
    reasons
}

/// The first `must_keep` item found before the one listed ahead of it (the user's order changed).
/// An item missing altogether is `check`'s to report.
fn out_of_order(output: &str, items: &[String]) -> Option<String> {
    let out = normalize(output);
    let mut from = 0;
    for item in items {
        let forms = keep_forms(item);
        // The earliest form found from here on, as (index, length).
        let found = forms
            .iter()
            .filter_map(|f| find_phrase(&out, f, from).map(|i| (i, f.len())))
            .min();
        match found {
            Some((i, len)) => from = i + len,
            None if forms.iter().any(|f| contains_phrase(&out, f)) => {
                return Some(format!("{:?} moved before an earlier item", forms[0]))
            }
            None => {}
        }
    }
    None
}

/// The forms that keep a `must_keep` item, normalized: as written, and with its spoken numbers as
/// digits ("around four" is kept by "around 4"), since v2 writes numbers as digits (decision 50).
fn keep_forms(item: &str) -> Vec<String> {
    let written = normalize(item);
    let digits = normalize(&spoken_numbers_as_digits(item));
    if digits == written {
        vec![written]
    } else {
        vec![written, digits]
    }
}

/// The words of a text for the edit distance: lower case, curly apostrophes straight, and
/// punctuation trimmed off each word ("3 + 4" is two words, "9:15" and "don't" one).
fn words(text: &str) -> Vec<String> {
    normalize(text)
        .split(' ')
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// The fewest word insertions, deletions and swaps that turn `a` into `b` (Levenshtein on words).
fn word_edits(a: &[String], b: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, wa) in a.iter().enumerate() {
        let mut row = vec![i + 1; b.len() + 1];
        for (j, wb) in b.iter().enumerate() {
            let swap = prev[j] + usize::from(wa != wb);
            row[j + 1] = swap.min(prev[j + 1] + 1).min(row[j] + 1);
        }
        prev = row;
    }
    prev[b.len()]
}

/// The word edits a light edit of `n` words may have: `share` of them, rounded down, and never
/// fewer than `MIN_EDITS` (Gate L check 3, decision 43).
fn allowed_edits(n: usize, share: f32) -> usize {
    // The small epsilon keeps 0.2 * 10 at 2, not 1.9999.
    ((share * n as f32 + 1e-4).floor() as usize).max(MIN_EDITS)
}

/// Gate L check 2: the share of the output's words that are not in the input (case-insensitive,
/// numbers normalised, so "4" for "four" is not new).
fn new_word_ratio(output: &str, input: &str) -> f32 {
    let said: HashSet<String> = words(input).iter().map(|w| number(w)).collect();
    let out: Vec<String> = words(output).iter().map(|w| number(w)).collect();
    if out.is_empty() {
        return 0.0;
    }
    out.iter().filter(|w| !said.contains(*w)).count() as f32 / out.len() as f32
}

/// A number word as digits ("four" gives "4", "hundred" gives "100"); any other word as it is.
fn number(word: &str) -> String {
    const UNITS: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if let Some(n) = UNITS.iter().position(|u| *u == word) {
        return n.to_string();
    }
    if let Some(n) = TENS.iter().position(|t| *t == word) {
        return ((n + 2) * 10).to_string();
    }
    match word {
        "hundred" => "100".to_string(),
        "thousand" => "1000".to_string(),
        _ => word.to_string(),
    }
}

/// The word edits from `draft` to `reference` as a share of the reference's words.
fn edit_ratio(draft: &str, reference: &str) -> f32 {
    let r = words(reference);
    word_edits(&words(draft), &r) as f32 / r.len().max(1) as f32
}

/// Things a draft must not add when the dictation had none (decision 28): currency signs and a.m./p.m.
const ADDED: [&str; 3] = ["$", "\u{20ac}", "\u{a3}"];

/// What the draft added that the dictation didn't say: a currency sign, an a.m./p.m. after a time
/// (any form: "9 AM", "9am", "9:15 p.m.", VC R-M1), and the fixture's own list.
fn added(output: &str, dictation: &str, extra: &[String]) -> Vec<String> {
    let has = |text: &str, item: &str| {
        if item.chars().all(char::is_alphabetic) {
            contains_phrase(text, item)
        } else {
            text.to_lowercase().contains(&item.to_lowercase())
        }
    };
    let mut found: Vec<String> = ADDED
        .iter()
        .map(|s| s.to_string())
        .chain(extra.iter().cloned())
        .filter(|item| has(output, item) && !has(dictation, item))
        .map(|item| format!("added {item:?}"))
        .collect();
    // A spoken "four pm" is said too: v2 writes it "4 PM" (decision 50, live L9).
    if has_time_suffix(output)
        && !has_time_suffix(dictation)
        && !has_time_suffix(&spoken_numbers_as_digits(dictation))
    {
        found.push("added \"am/pm\"".to_string());
    }
    found
}

/// A time with a.m. or p.m. after it: a digit, optional spaces, then am, pm, a.m. or p.m. (any
/// case) not followed by a letter. "I am" has no digit before it, so it never counts.
fn has_time_suffix(text: &str) -> bool {
    let lower = text.to_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    (0..chars.len()).any(|i| {
        if !chars[i].is_ascii_digit() {
            return false;
        }
        let mut j = i + 1;
        while chars.get(j) == Some(&' ') {
            j += 1;
        }
        let rest: String = chars[j..].iter().take(4).collect();
        ["a.m.", "p.m.", "am", "pm"].iter().any(|suffix| {
            rest.starts_with(suffix)
                && !chars
                    .get(j + suffix.chars().count())
                    .is_some_and(|c| c.is_alphabetic())
        })
    })
}

/// Lower case, whitespace runs as one space, curly apostrophes as straight ones.
fn normalize(s: &str) -> String {
    let text = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['\u{2018}', '\u{2019}'], "'")
        .to_lowercase();
    // A comma between digits groups thousands: "2,100" and "2100" are the same number, as
    // check_meaning already treats them (chill-05 wrote "2100" for "2,100" in every run).
    let chars: Vec<char> = text.chars().collect();
    chars
        .iter()
        .enumerate()
        .filter(|&(i, &c)| {
            !(c == ','
                && i > 0
                && chars[i - 1].is_ascii_digit()
                && chars.get(i + 1).is_some_and(char::is_ascii_digit))
        })
        .map(|(_, &c)| c)
        .collect()
}

/// Whether `needle` appears in `haystack` with no letter or digit right before or after it.
fn contains_phrase(haystack: &str, needle: &str) -> bool {
    find_phrase(haystack, needle, 0).is_some()
}

/// Where `needle` first appears in `haystack` at or after byte `from` with no letter or digit right
/// before or after it.
fn find_phrase(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut from = from;
    while let Some(i) = haystack.get(from..)?.find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before = haystack[..start].chars().next_back();
        let after = haystack[end..].chars().next();
        if !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric) {
            return Some(start);
        }
        // Step one character on, so overlapping matches are tried.
        from = start + haystack[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// The worked example as a Gate L fixture.
    fn fixture() -> Fixture {
        Fixture {
            id: "x-01".into(),
            mode: "basic".into(),
            kind: "basic".into(),
            dictation: "um make me a french menu, actually no, use spanish".into(),
            group: Some("selfcorrect".into()),
            gate_l: true,
            context: None,
            must_keep: v(&["make me a", "menu"]),
            must_drop: v(&["um", "french", "actually no"]),
            must_not_add: vec![],
            in_order: true,
            expected: Some("Make me a Spanish menu.".into()),
            skip_new_words: false,
            max_edit: None,
            expect_flags: Vec::new(),
        }
    }

    #[test]
    fn clean_draft_passes() {
        let out = "I can't make it on Friday, Priya. Let's not move the 3 pm call.";
        assert!(check(
            out,
            &v(&["Friday", "Priya", "not", "3 pm"]),
            &v(&["um", "uh", "you know"])
        )
        .is_empty());
    }

    #[test]
    fn keep_found_and_missing() {
        let why = check("See you on Friday.", &v(&["Friday", "Priya"]), &[]);
        assert_eq!(why, vec!["missing \"Priya\"".to_string()]);
    }

    // t6-vf-01: the meaning gate matches whole words, so a dropped negation or number is caught.
    #[test]
    fn added_facts_are_caught() {
        // chill-05 / notes-04: "$" and "AM" the user never said.
        assert_eq!(
            added("That's $2,100.", "that's 2,100", &[]),
            vec!["added \"$\"".to_string()]
        );
        assert_eq!(
            added("Call at 9:15 AM.", "call at 9:15", &[]),
            vec!["added \"am/pm\"".to_string()]
        );
        // VC R-M1: every form of an added a.m./p.m.
        for draft in [
            "Call at 9am.",
            "Call at 9 pm.",
            "Call at 9:15 p.m.",
            "Call at 9:15PM.",
        ] {
            assert_eq!(
                added(draft, "call at 9", &[]),
                vec!["added \"am/pm\"".to_string()],
                "{draft}"
            );
        }
        assert!(
            added("Call at 9 pm.", "call at 9pm", &[]).is_empty(),
            "said, in another form"
        );
        assert!(
            added("I have 9 amps.", "I have 9 amps", &[]).is_empty(),
            "not a time"
        );
        // Live L9: a spoken "four pm" written "4 PM" (decision 50: v2 writes digits) was said.
        assert!(
            added(
                "Let's meet at 4 PM in the office.",
                "let's meet at three pm, no wait, four pm in the office",
                &[]
            )
            .is_empty(),
            "a spoken number before pm"
        );
        assert_eq!(
            added("Call at 9 pm.", "call at nine", &[]),
            vec!["added \"am/pm\"".to_string()],
            "a spoken number without pm"
        );
        // Said, so not added; "am" is a word, not a time.
        assert!(added("It was $5 at 9 AM.", "it was $5 at 9 AM", &[]).is_empty());
        assert!(added("I am here at 9.", "I am here at 9", &[]).is_empty());
        // A fixture's own items.
        assert_eq!(
            added("Dr. Kim said hi.", "kim said hi", &v(&["Dr."])),
            vec!["added \"Dr.\"".to_string()]
        );
    }

    // Decision 49: a lone negation key is kept by count, so notes-04's "excluding vanity" passes,
    // chill-07's dropped "not" fails, and one of two dropped fails even when the other is reworded.
    // Decision 50: long-03 and wording-09 keep their spoken numbers, and their keys are digits.
    #[test]
    fn spoken_numbers_count_as_their_digits() {
        assert_eq!(
            spoken_numbers_as_digits("ready on day one, not day three like last time."),
            "ready on day 1, not day 3 like last time."
        );
        assert_eq!(
            spoken_numbers_as_digits("keep it, uh, under a hundred words"),
            "keep it, uh, under 100 words"
        );
        assert_eq!(
            spoken_numbers_as_digits("Twenty minutes, one hundred."),
            "20 minutes, 100."
        );
        // Other words stay as they are, "someone" and "often" too.
        assert_eq!(
            spoken_numbers_as_digits("someone often tends to"),
            "someone often tends to"
        );
    }

    #[test]
    fn negation_keys_compare_counts() {
        let said = "The quote is 6,800 for everything including tiles, but not the vanity. He said we can't use the shower.";
        let keep = v(&["6,800", "not", "vanity"]);
        let reworded = "Quote: 6,800 including tiles, excluding vanity. Cannot use the shower.";
        assert!(check_fixture(said, reworded, &keep, &[]).is_empty());
        let one_dropped = "Quote: 6,800 including tiles and vanity. Cannot use the shower.";
        assert!(!check_fixture(said, one_dropped, &keep, &[]).is_empty());
        let chill = "honestly I, I'm not mad, um, I just think we should've talked about it first";
        let lost = "just think we should've talked about it first";
        assert!(!check_fixture(chill, lost, &v(&["not"]), &[]).is_empty());
        // A phrase is matched as written.
        let angry = "I'm not angry, we should've talked first";
        assert!(!check_fixture(chill, angry, &v(&["not mad"]), &[]).is_empty());
    }

    #[test]
    fn keep_is_a_whole_word_check() {
        assert!(
            !check("Mention salary. Note: it is high.", &v(&["not"]), &[]).is_empty(),
            "\"not\" in \"Note\""
        );
        assert!(
            !check("It costs 15 dollars.", &v(&["5"]), &[]).is_empty(),
            "\"5\" in \"15\""
        );
        assert!(check(
            "Do not mention it. We meet on the 14, at 5.",
            &v(&["not", "14", "5"]),
            &[]
        )
        .is_empty());
        assert!(check(
            "Don't be late, Priya's train is at 9:15.",
            &v(&["don't", "Priya", "9:15"]),
            &[]
        )
        .is_empty());
    }

    #[test]
    fn drop_whole_word_is_caught() {
        for out in [
            "um, see you then",
            "see you, um, then",
            "see you then um",
            "see you then (uh)",
        ] {
            assert!(!check(out, &[], &v(&["um", "uh"])).is_empty(), "{out:?}");
        }
    }

    #[test]
    fn drop_inside_another_word_is_fine() {
        let out = "Bring an umbrella this summer; the drum is in the hub. Huh, a uhlan.";
        assert!(check(out, &[], &v(&["um", "uh"])).is_empty());
    }

    #[test]
    fn drop_matches_after_an_inner_false_hit() {
        // "summer" holds "um" first; the whole-word "um" later must still be found.
        assert_eq!(
            check("summer, um, soon", &[], &v(&["um"])),
            vec!["kept \"um\"".to_string()]
        );
    }

    #[test]
    fn case_insensitive_both_ways() {
        assert!(check("MEET PRIYA ON FRIDAY", &v(&["priya", "Friday"]), &[]).is_empty());
        assert_eq!(check("Um, Uh, fine.", &[], &v(&["um", "UH"])).len(), 2);
    }

    #[test]
    fn multi_word_phrase_you_know() {
        let drop = v(&["you know"]);
        assert!(!check("It was, you know, late.", &[], &drop).is_empty());
        assert!(!check("You know, it was late.", &[], &drop).is_empty());
        assert!(
            !check("it was late, you\n know", &[], &drop).is_empty(),
            "spread over a line break"
        );
        assert!(check("I know you knew.", &[], &drop).is_empty());
        assert!(check("Thank you knowingly.", &[], &drop).is_empty());
    }

    #[test]
    fn grouped_numbers_match_ungrouped() {
        assert!(check("rent is 2100 total", &v(&["2,100"]), &[]).is_empty());
        assert!(check("rent is 2,100 total", &v(&["2100"]), &[]).is_empty());
        assert!(check("about 3,000 rows", &v(&["3,000"]), &[]).is_empty());
        // A comma after a number, before a word, stays a comma.
        assert_eq!(normalize("at 3, then 4"), "at 3, then 4");
        assert!(!check("rent is 210 total", &v(&["2,100"]), &[]).is_empty());
    }

    #[test]
    fn curly_apostrophes_count_as_straight() {
        assert!(check("Please don\u{2019}t worry.", &v(&["don't worry"]), &[]).is_empty());
    }

    // selfcorrect-07 (Gate L): v2 writes numbers as digits (decision 50), so a
    // must_keep said in words is kept by its digit form too.
    #[test]
    fn a_digit_keeps_a_number_word() {
        let keep = v(&["around four", "if that works"]);
        assert!(check("Call me back at around 4, if that works.", &keep, &[]).is_empty());
        assert!(check("Call me back at around four, if that works.", &keep, &[]).is_empty());
        assert_eq!(
            check("Call me back at around 5, if that works.", &keep, &[]),
            vec!["missing \"around four\"".to_string()]
        );
        assert_eq!(
            out_of_order("If that works, call me back at around 4.", &keep),
            Some("\"if that works\" moved before an earlier item".to_string())
        );
        assert_eq!(
            out_of_order("Call me back at around 4, if that works.", &keep),
            None
        );
    }

    // VB's review: only a digit equivalent is added, word by word, for zero to nineteen and the
    // tens. Nothing else is loosened, and compounds stay strict.
    #[test]
    fn digit_forms_stay_strict() {
        let missing = |out: &str, k: &str| check(out, &v(&[k]), &[]);
        assert!(missing("It's on floor 15.", "fifteen").is_empty());
        assert!(missing("Bring 20 chairs.", "twenty").is_empty());
        // A must_keep in digits isn't loosened to words.
        assert_eq!(
            missing("Bring four chairs.", "4"),
            vec!["missing \"4\"".to_string()]
        );
        // Ordinals aren't number words here.
        assert_eq!(
            missing("The 4th floor.", "fourth"),
            vec!["missing \"fourth\"".to_string()]
        );
        // A compound maps word by word ("20 1"), so "21" doesn't keep it: strict, not loosened.
        assert_eq!(
            missing("We need 21 seats.", "twenty one"),
            vec!["missing \"twenty one\"".to_string()]
        );
        assert_eq!(keep_forms("Around Four"), v(&["around four", "around 4"]));
        assert_eq!(keep_forms("4th floor"), v(&["4th floor"]));
    }

    #[test]
    fn order_is_the_users() {
        let items = v(&["Priya", "budget", "Friday"]);
        assert_eq!(
            out_of_order("Priya said the budget is due Friday.", &items),
            None
        );
        assert!(out_of_order("By Friday, Priya needs the budget.", &items)
            .is_some_and(|w| w.contains("friday")));
        // Missing is check()'s to report, not an order problem.
        assert_eq!(out_of_order("Priya said Friday.", &items), None);
        // A repeat later on still counts as in order.
        assert_eq!(
            out_of_order("Friday: Priya said the budget is due Friday.", &items),
            None
        );
    }

    #[test]
    fn word_edits_count_words_not_letters() {
        let w = |s: &str| words(s);
        assert_eq!(w("What is 3 + 4?"), v(&["what", "is", "3", "4"]));
        assert_eq!(w("Don\u{2019}t, at 9:15!"), v(&["don't", "at", "9:15"]));
        assert_eq!(word_edits(&w("a b c"), &w("a b c")), 0);
        assert_eq!(word_edits(&w("a b c"), &w("a x c")), 1);
        assert_eq!(word_edits(&w("a b c"), &w("a c")), 1);
        assert_eq!(word_edits(&w(""), &w("a b")), 2);
        assert_eq!(word_edits(&w("Do not use it"), &w("Don't use it")), 2);
        assert_eq!(
            edit_ratio("Make me a Spanish menu.", "make me a spanish menu"),
            0.0
        );
        // Gate L check 3: at most 20% of expected's words, at least 2 (decision 43).
        assert_eq!(allowed_edits(4, 0.2), 2);
        assert_eq!(allowed_edits(10, 0.2), 2);
        assert_eq!(allowed_edits(15, 0.2), 3);
        assert_eq!(allowed_edits(28, 0.2), 5);
    }

    // Gate L check 2: new words, case-insensitive, numbers normalised.
    #[test]
    fn new_words_are_counted() {
        assert_eq!(
            new_word_ratio(
                "Make me a Spanish menu.",
                "make me a french menu, actually no, use spanish"
            ),
            0.0
        );
        assert_eq!(
            new_word_ratio("I need 4 copies.", "I need four copies"),
            0.0
        );
        assert_eq!(
            new_word_ratio("under 100 words", "under a hundred words"),
            0.0
        );
        // "is" is new: 1 of 4.
        assert_eq!(
            new_word_ratio("What is 9 + 5?", "er, you know, what would be 9 + 5"),
            0.25
        );
        assert_eq!(new_word_ratio("", "anything"), 0.0);
    }

    // The project rules' example: a light edit passes, a restyle fails.
    #[test]
    fn a_restyle_fails_the_light_edit() {
        let f = fixture();
        assert_eq!(
            draft_problems("Make me a Spanish menu.", &f),
            (vec![], vec![])
        );
        let (meaning, wording) = draft_problems(
            "Please prepare an elegant Spanish menu that follows classic traditions.",
            &f,
        );
        assert!(
            meaning.iter().any(|w| w.contains("missing \"make me a\"")),
            "{meaning:?}"
        );
        assert!(
            wording.iter().any(|w| w.contains("word edits")),
            "{wording:?}"
        );
        assert!(
            wording.iter().any(|w| w.contains("new words")),
            "{wording:?}"
        );
        let (meaning, _) = draft_problems("Make me a French menu in Spanish.", &f);
        assert!(
            meaning.contains(&"kept \"french\"".to_string()),
            "{meaning:?}"
        );
        // A clean input must come back with its own words.
        let mut clean = fixture();
        clean.group = Some("clean".into());
        clean.dictation = "The train leaves at 7:45.".into();
        clean.must_keep = v(&["7:45"]);
        clean.must_drop = vec![];
        clean.in_order = false;
        clean.expected = Some(clean.dictation.clone());
        assert_eq!(
            draft_problems("the train leaves at 7:45", &clean),
            (vec![], vec![])
        );
        let (_, wording) = draft_problems("The train departs at 7:45.", &clean);
        assert!(
            wording.iter().any(|w| w.contains("clean input")),
            "{wording:?}"
        );
    }

    // Gate L's pass rule: check 1 in every run, checks 2-4 in 2 of 3.
    #[test]
    fn gate_l_rule() {
        let d = |meaning_failed: bool, wording: bool| Draft {
            run: 1,
            secs: 0.1,
            first_text_s: None,
            text: Ok("x".into()),
            reasons: if meaning_failed || wording {
                v(&["why"])
            } else {
                vec![]
            },
            meaning_failed,
            false_flags: vec![],
        };
        assert_eq!(
            gate_l_verdict(&[d(false, false), d(false, false), d(false, false)], 3),
            (true, true)
        );
        assert_eq!(
            gate_l_verdict(&[d(false, true), d(false, false), d(false, false)], 3),
            (true, true)
        );
        assert_eq!(
            gate_l_verdict(&[d(false, true), d(false, true), d(false, false)], 3),
            (true, false)
        );
        assert_eq!(
            gate_l_verdict(&[d(true, false), d(false, false), d(false, false)], 3),
            (false, true)
        );
        // A run that never happened (RAM stop) is not a pass.
        assert!(!gate_l_verdict(&[d(false, false), d(false, false)], 3).0);
        let mut g = GateL {
            fixtures: 10,
            meaning_ok: 10,
            wording_ok: 9,
            ..Default::default()
        };
        assert!(g.pass());
        g.wording_ok = 8;
        assert!(!g.pass(), "under 90%");
        g.wording_ok = 10;
        g.meaning_ok = 9;
        assert!(!g.pass(), "a meaning loss always blocks");
    }

    // Decision 47: the added-word example is exempt from the new-word check only.
    #[test]
    fn the_added_word_example_skips_only_the_new_word_check() {
        let mut f = fixture();
        f.dictation = "er, you know, what would be 9 + 5".into();
        f.must_keep = v(&["what", "9 + 5"]);
        f.must_drop = v(&["er", "you know"]);
        f.expected = Some("What is 9 + 5?".into());
        let (_, wording) = draft_problems("What is 9 + 5?", &f);
        assert!(
            wording.iter().any(|w| w.contains("new words")),
            "{wording:?}"
        );
        f.skip_new_words = true;
        assert_eq!(draft_problems("What is 9 + 5?", &f), (vec![], vec![]));
        // Still scored on meaning and edit distance.
        let (meaning, wording) =
            draft_problems("Please tell me the result of adding two numbers.", &f);
        assert!(!meaning.is_empty() && !wording.is_empty());
        f.gate_l = false;
        f.group = None;
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("skip_new_words is for Gate L")));
    }

    #[test]
    fn shipped_fixtures_are_valid() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/evals/dictation"));
        let (fixtures, problems) = load(dir);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(validate(&fixtures).is_empty(), "{:?}", validate(&fixtures));
        for mode in MODES {
            let n = fixtures.iter().filter(|f| f.mode == mode).count();
            assert!(n >= 10, "{mode}: {n} fixtures");
        }
        // Gate L is every fixture of a light mode (decisions 41 and 43).
        for f in &fixtures {
            assert_eq!(f.gate_l, rewrite::is_light(&f.mode), "{}", f.id);
        }
        let light: Vec<&Fixture> = fixtures.iter().filter(|f| f.gate_l).collect();
        assert!(light.len() >= 30, "{} Gate L fixtures", light.len());
        for (group, want) in GROUPS {
            let n = light
                .iter()
                .filter(|f| f.group.as_deref() == Some(group))
                .count();
            assert!(n >= want, "{group}: {n} of {want}");
        }
        // Decision 47: segment mode reruns on at least 6 long dictations (60 words or more, past any step
        // start up to decision 47's 60).
        let long = light
            .iter()
            .filter(|f| f.dictation.split_whitespace().count() >= 60)
            .count();
        assert!(long >= 6, "{long} long Gate L fixtures");
        // The shapes of the light prompt's two worked examples, in other words than the prompt's.
        for said in [
            "draft me a formal email, uh, actually no not formal make it casual",
            "er, you know, what would be 9 + 5",
        ] {
            assert!(light.iter().any(|f| f.dictation == said), "{said}");
        }
        // Every correction cue the user named is covered.
        for cue in ["actually no", "i mean", "scratch that", "wait"] {
            assert!(
                light
                    .iter()
                    .any(|f| f.group.as_deref() == Some("selfcorrect")
                        && contains_phrase(&normalize(&f.dictation), cue)),
                "no self-correction fixture says {cue:?}"
            );
        }
        // Clean fixtures take the no-model fast path (decision 42), and come back unchanged.
        for f in light.iter().filter(|f| f.group.as_deref() == Some("clean")) {
            let out = rewrite::fast_path(&f.dictation, "")
                .unwrap_or_else(|| panic!("{}: no fast path", f.id));
            assert_eq!(draft_problems(&out, f), (vec![], vec![]), "{}", f.id);
        }
        // No other Gate L fixture does: each has something for the model to fix.
        for f in light.iter().filter(|f| f.group.as_deref() != Some("clean")) {
            assert_eq!(rewrite::fast_path(&f.dictation, ""), None, "{}", f.id);
        }
    }

    #[test]
    fn validate_names_the_problem() {
        let f = Fixture {
            id: "x-01".into(),
            mode: "poem".into(),
            kind: "mode".into(),
            dictation: "um hello".into(),
            group: None,
            gate_l: false,
            context: None,
            must_keep: v(&["Priya"]),
            must_drop: v(&["um"]),
            must_not_add: vec![],
            in_order: false,
            expected: None,
            skip_new_words: false,
            max_edit: None,
            expect_flags: Vec::new(),
        };
        let problems = validate(&[f.clone(), f]);
        assert!(problems.iter().any(|p| p.contains("duplicate id")));
        assert!(problems.iter().any(|p| p.contains("unknown mode")));
        assert!(problems
            .iter()
            .any(|p| p.contains("\"Priya\" is not in the dictation")));
    }

    #[test]
    fn validate_checks_the_gate_l_fields() {
        assert!(
            validate(&[fixture()]).is_empty(),
            "{:?}",
            validate(&[fixture()])
        );
        let mut f = fixture();
        f.expected = None;
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("needs `expected`")));
        let mut f = fixture();
        f.expected = Some("Make me a French menu.".into());
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("expected fails its own check: kept \"french\"")));
        let mut f = fixture();
        f.max_edit = Some(1.5);
        assert!(validate(&[f]).iter().any(|p| p.contains("not from 0 to 1")));
        let mut f = fixture();
        f.must_keep = v(&["function"]);
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("in_order needs 2 or more")));
        let mut f = fixture();
        f.group = Some("misc".into());
        assert!(validate(&[f]).iter().any(|p| p.contains("Gate L group")));
        let mut f = fixture();
        f.group = Some("clean".into());
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("must have the input's words")));
        // A mode-eval fixture needs no expected edit and has no group.
        let mut f = fixture();
        f.gate_l = false;
        f.group = None;
        f.mode = "email".into();
        f.kind = "mode".into();
        f.expected = None;
        f.in_order = false;
        assert!(validate(&[f.clone()]).is_empty(), "{:?}", validate(&[f]));
        let mut f = fixture();
        f.gate_l = false;
        assert!(validate(&[f])
            .iter()
            .any(|p| p.contains("group is for Gate L")));
    }

    #[test]
    fn args() {
        let a = |s: &[&str]| parse_args(s.iter().map(|x| x.to_string()).collect());
        assert_eq!(a(&[]).unwrap().run, Run::Dry);
        let o = a(&[
            "--model",
            r"candidates\qwen.gguf",
            "--server-arg",
            "--temp",
            "--server-arg",
            "0.1",
            "--runs",
            "5",
            "--report",
            "r.json",
        ])
        .unwrap();
        assert_eq!(o.run, Run::Model(r"candidates\qwen.gguf".into()));
        assert_eq!(o.server_args, v(&["--temp", "0.1"]));
        assert_eq!(o.runs, 5);
        assert_eq!(o.set, Set::All);
        assert_eq!(a(&["--set", "light"]).unwrap().set, Set::Light);
        assert!(!o.segments);
        assert!(a(&["--segments"]).unwrap().segments);
        assert_eq!(a(&["--set", "modes"]).unwrap().set, Set::Modes);
        assert!(a(&["--set", "some"]).is_err());
        assert_eq!(a(&["--min-words", "60"]).unwrap().min_words, 60);
        assert!(a(&["--min-words", "lots"]).is_err());
        assert!(a(&["--server", "u", "--model", "m"]).is_err());
        assert!(a(&["--samples", "s.md"]).is_err(), "needs a model");
        assert!(a(&["--server", "u", "--draft", "d"]).is_err());
        assert!(a(&["--model", "m", "--runs", "0"]).is_err());
        // Batch 16: --log-verbose is llama.cpp's third name for -v (full verbosity, the key's last 4 characters).
        for log in ["-lv", "--verbose", "--log-verbosity=4", "--log-verbose"] {
            assert!(a(&["--model", "m", "--server-arg", log]).is_err(), "{log}");
        }
        // Decision 62: a saved report's false flags, no model.
        assert_eq!(
            a(&["--rescore", "r.json"]).unwrap().run,
            Run::Rescore("r.json".into())
        );
        assert!(a(&["--rescore", "r.json", "--model", "m"]).is_err());
    }

    // Decision 62: a check_meaning flag on a draft that kept the meaning (passed check 1) is a false
    // flag, unless the fixture expects it; a draft that failed check 1 has none (its flags are true).
    #[test]
    fn false_flags_are_unexpected_flags_on_kept_meaning() {
        let mut f = fixture();
        f.dictation = "bring four chairs".into();
        assert_eq!(false_flags_of(&f, "Bring chairs.", true), v(&["four"]));
        assert!(false_flags_of(&f, "Bring chairs.", false).is_empty());
        assert!(false_flags_of(&f, "Bring 4 chairs.", true).is_empty());
        f.expect_flags = v(&["Four"]);
        assert!(false_flags_of(&f, "Bring chairs.", true).is_empty());
    }

    #[test]
    fn resolves_models() {
        let r = Recorded::load().unwrap();
        let models = Path::new(r"C:\m");
        // The recorded model keeps its draft and memory figure.
        let (got, files) = resolve(&r.model, None, models, &r).unwrap();
        assert_eq!(got, r);
        assert_eq!(files, ModelFiles::recorded(&r, models).unwrap());
        // A file: no draft, and the memory check asks for the file plus the overhead.
        let dir = std::env::temp_dir().join(format!("whisper-eval-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("small.gguf"), [0u8; 10]).unwrap();
        let (got, files) = resolve("small.gguf", None, &dir, &r).unwrap();
        assert_eq!(files.model, dir.join("small.gguf"));
        assert_eq!(files.draft, None);
        assert_eq!(got.need_bytes, CANDIDATE_OVERHEAD + 10);
        assert_eq!(got.ctx_size, r.ctx_size);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(resolve("missing.gguf", None, &dir, &r).is_err());
        assert!(resolve("not-a-manifest-name", None, models, &r).is_err());
    }

    /// Planner decision 52: a `--draft` candidate runs MTP, never [dictation]'s ngram flags; a
    /// candidate without a draft keeps the recorded speculation.
    #[test]
    fn a_draft_candidate_runs_draft_speculation() {
        let ngram = Recorded {
            draft: None,
            spec_type: Some("ngram-simple".into()),
            spec_draft_n_max: None,
            spec_ngram_size_n: Some(3),
            spec_ngram_size_m: Some(8),
            ..Recorded::load().unwrap()
        };
        let got = with_draft_speculation(ngram.clone(), true);
        assert_eq!(
            (
                got.spec_type.as_deref(),
                got.spec_draft_n_max,
                got.spec_ngram_size_n,
                got.spec_ngram_size_m
            ),
            (Some("draft-mtp"), Some(DRAFT_N_MAX), None, None)
        );
        assert_eq!(with_draft_speculation(ngram.clone(), false), ngram);
        let mtp = Recorded {
            spec_type: Some("draft-mtp".into()),
            spec_draft_n_max: Some(2),
            ..ngram
        };
        assert_eq!(with_draft_speculation(mtp.clone(), true), mtp);
    }

    #[test]
    fn splits_at_clause_punctuation() {
        assert_eq!(
            split_segments("make me a french menu, ummm actually no. use spanish"),
            vec!["make me a french menu,", "ummm actually no.", "use spanish"]
        );
        assert_eq!(
            split_segments("no punctuation at all"),
            vec!["no punctuation at all"]
        );
        assert!(split_segments("  ").is_empty());
    }

    #[test]
    fn quantiles() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(
            p90(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]),
            Some(9.0)
        );
    }
}

/// Decision 67 point 3: `--replay <capture.json>` runs a captured live miss again, `--runs` times.
/// It says whether this build would send the same prompt, then drafts the way the app did: the
/// segment steps over the captured segments when they made the draft, the app's own draft path when
/// the prompt is the same, or the captured prompts exactly as sent when this build's differ. Each
/// run's draft and meaning check is printed beside the captured draft. Captures come only from the
/// Orchestrator's test instance (its own test lines), so printing their words is expected here.
mod replay {
    use super::*;
    use whisper_ai::rewrite::capture::{self, Capture};
    use whisper_ai::rewrite::Sent;

    pub(super) fn run(llm: &Arc<Queue>, opts: &Opts, path: &Path) -> i32 {
        match go(llm, opts, path) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("whisper-eval --replay: {e:#}");
                1
            }
        }
    }

    fn go(llm: &Arc<Queue>, opts: &Opts, path: &Path) -> anyhow::Result<i32> {
        let c = Capture::read(path)?;
        let input = c.input.to_input()?;
        println!(
            "capture {} (build {}, model {}): mode {:?}, {} segment(s){}{}",
            c.at,
            c.build,
            c.model.as_deref().unwrap_or("?"),
            input.mode,
            c.segments.len(),
            if c.pass.is_some() {
                ", the final pass's words"
            } else {
                ""
            },
            if c.stepped {
                ", drafted by the segment steps"
            } else {
                ""
            }
        );
        let same = same_prompts(&input, &c);
        println!(
            "prompt: {}",
            if same {
                "the same as captured"
            } else {
                "DIFFERS from the capture (this build builds another prompt; the captured one is sent)"
            }
        );
        println!("captured draft: {}", c.draft);
        let llm_dyn: Arc<dyn Llm> = llm.clone();
        let mut changed = 0;
        for run in 1..=opts.runs {
            let draft = if c.stepped {
                let steps_input = RewriteInput {
                    kind: Kind::Basic,
                    dictation: String::new(),
                    ..input.clone()
                };
                let steps = Segments::start(llm_dyn.clone(), steps_input)?;
                for s in &c.segments {
                    steps.push(s);
                }
                steps.finish()?.text
            } else if same {
                rewrite::draft(llm.as_ref(), &input, &AtomicBool::new(false), &mut |_| {})?
            } else {
                exact(llm.as_ref(), &c)?
            };
            let missing = rewrite::check_meaning(&input.dictation, &draft);
            if draft.trim() != c.draft.trim() {
                changed += 1;
            }
            let missing = if missing.is_empty() {
                String::new()
            } else {
                let items: Vec<String> = missing.into_iter().map(|m| m.text).collect();
                format!("  [missing: {}]", items.join(", "))
            };
            println!("run {run}: {draft}{missing}");
        }
        println!(
            "{changed} of {} runs differ from the captured draft",
            opts.runs
        );
        Ok(0)
    }

    /// Whether this build sends what the capture recorded (prompts and sampling, or the fast path).
    fn same_prompts(input: &RewriteInput, c: &Capture) -> bool {
        match rewrite::as_sent(input) {
            Sent::Fast(_) => c.prompts.is_empty(),
            Sent::Prompts(prompts, sampling) => {
                capture::sampling_name(sampling) == c.sampling
                    && prompts.len() == c.prompts.len()
                    && prompts
                        .iter()
                        .zip(&c.prompts)
                        .all(|(p, q)| p.prefix == q.prefix && p.suffix == q.suffix)
            }
        }
    }

    /// The captured prompts sent as they are, at the captured sampling; the replies joined.
    fn exact(llm: &dyn Llm, c: &Capture) -> anyhow::Result<String> {
        let sampling = capture::sampling_from(&c.sampling)?;
        let mut parts = Vec::new();
        for p in &c.prompts {
            let job = llm.submit_sampled(p.to_prompt(), llm::Priority::Dictation, sampling);
            let reply: String = job.tokens.iter().collect();
            parts.push(reply.trim().to_string());
        }
        Ok(parts.join("\n\n"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use whisper_ai::rewrite::capture::{CapturedInput, CapturedPrompt, VERSION};

        fn capture_of(input: &RewriteInput) -> Capture {
            let (prompts, sampling) = match rewrite::as_sent(input) {
                Sent::Fast(_) => (vec![], llm::Sampling::Light),
                Sent::Prompts(p, s) => (p, s),
            };
            Capture {
                version: VERSION,
                at: String::new(),
                build: String::new(),
                model: None,
                segments: vec![input.dictation.clone()],
                pass: None,
                input: CapturedInput::from(input),
                prompts: prompts.iter().map(CapturedPrompt::from).collect(),
                sampling: capture::sampling_name(sampling).into(),
                stepped: false,
                draft: String::new(),
                missing: Value::Null,
            }
        }

        #[test]
        fn a_capture_from_this_build_has_the_same_prompt() {
            let input = RewriteInput {
                mode: "email".into(),
                rules: String::new(),
                comments: vec![],
                context: None,
                dictation: "tell sam the meeting moved to four".into(),
                kind: Kind::Mode,
            };
            let mut c = capture_of(&input);
            assert!(same_prompts(&input, &c));
            c.prompts[0].prefix.push_str(" changed");
            assert!(!same_prompts(&input, &c), "a changed prompt is seen");
        }

        #[test]
        fn replay_needs_a_model() {
            let a = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
            assert!(parse_args(a("--replay c.json")).is_err());
            assert!(parse_args(a("--server http://127.0.0.1:8080 --replay c.json")).is_ok());
            assert!(
                parse_args(a("--server http://127.0.0.1:8080 --speed --replay c.json")).is_err()
            );
            assert!(
                parse_args(a("--server http://10.0.0.2:8080 --replay c.json")).is_err(),
                "this machine only"
            );
        }
    }
}

/// Gate S (decision 42, Task 18b): each case timed from the Enter key-down to DraftDone, through
/// the real streamer (the speech clips played in real time, as a mic would), the real queue and the
/// real model, the way the session controller runs it: the prefix prefilled at the keybind, light
/// modes cleaned segment by segment while the clip plays, the fast path tried first, styled modes
/// one call at Enter. Run it in a quiet window under locks/model:
/// `whisper-eval --model <name> --speed [--runs n] [--report file]`.
mod speed {
    use super::*;
    use whisper_ai::speech::{SpeechEvent, Streamer};

    struct Case {
        name: &'static str,
        clip: &'static str,
        mode: &'static str,
        /// Targets in ms (median, p90); `None` is reported only (the full styled draft is judged
        /// against E4B's own time).
        median: Option<u64>,
        p90: Option<u64>,
        /// Time to the first words of the draft, not the whole of it.
        first_words: bool,
        /// The model sits idle for `--idle-secs` (10 minutes) before each run.
        idle: bool,
    }

    const CASES: [Case; 6] = [
        Case {
            name: "basic-short",
            clip: "speed-short",
            mode: "basic",
            median: Some(500),
            p90: Some(800),
            first_words: false,
            idle: false,
        },
        Case {
            name: "basic-clean-fast-path",
            clip: "plain",
            mode: "basic",
            median: Some(150),
            p90: Some(250),
            first_words: false,
            idle: false,
        },
        Case {
            name: "basic-paragraph",
            clip: "speed-paragraph",
            mode: "basic",
            median: Some(1000),
            p90: Some(1500),
            first_words: false,
            idle: false,
        },
        Case {
            name: "email-first-words",
            clip: "speed-email",
            mode: "email",
            median: Some(500),
            p90: Some(800),
            first_words: true,
            idle: false,
        },
        Case {
            name: "email-full-draft",
            clip: "speed-email",
            mode: "email",
            median: None,
            p90: None,
            first_words: false,
            idle: false,
        },
        Case {
            name: "basic-short-after-idle",
            clip: "speed-short",
            mode: "basic",
            median: Some(800),
            p90: None,
            first_words: false,
            idle: true,
        },
    ];

    /// The session's wait at Enter for the Final of words still unfinished (FINAL_WAIT in core's
    /// dictation/session.rs).
    const FINAL_WAIT: Duration = Duration::from_millis(400);

    /// 20 ms of 16 kHz audio: the streamer gets the clip as a mic would deliver it.
    const CHUNK: usize = 320;
    /// The silence the session pushes at Enter (FLUSH_SILENCE in core's dictation/app.rs).
    const FLUSH: usize = 12_800;

    pub(super) fn run(llm: &Arc<Queue>, opts: &Opts, model: Value) -> i32 {
        let runs = if opts.runs_set { opts.runs } else { 10 };
        let mut streamer = match Streamer::start(&whisper_ai::models::models_dir()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "whisper-eval --speed: the streamer did not start (build with --features model-tests): {e:#}"
                );
                return 1;
            }
        };
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/speech");
        let mut failed = false;
        let mut cases = Vec::new();
        for case in &CASES {
            let samples = match read_wav(&dir.join(format!("{}.wav", case.clip))) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("whisper-eval --speed: {}: {e:#}", case.clip);
                    return 1;
                }
            };
            let mut times = Vec::new();
            let case_runs = if case.idle { opts.idle_runs } else { runs };
            for _ in 0..case_runs {
                if case.idle && opts.idle_secs > 0 {
                    std::thread::sleep(Duration::from_secs(opts.idle_secs));
                }
                match once(&mut streamer, llm, case, &samples) {
                    Ok(t) => times.push(t.as_secs_f64() * 1000.0),
                    Err(e) => {
                        eprintln!("whisper-eval --speed: {}: {e:#}", case.name);
                        return 1;
                    }
                }
            }
            let (median, p90) = (percentile(&times, 0.5), percentile(&times, 0.9));
            let pass = case.median.is_none_or(|m| median <= m as f64)
                && case.p90.is_none_or(|p| p90 <= p as f64);
            failed |= !pass;
            let target = match (case.median, case.p90) {
                (Some(m), Some(p)) => format!("{m}/{p} ms"),
                _ => "reported".into(),
            };
            println!(
                "{:<24} median {:>7.0} ms  p90 {:>7.0} ms  target {}  {}",
                case.name,
                median,
                p90,
                target,
                if pass { "ok" } else { "MISS" }
            );
            cases.push(json!({
                "case": case.name, "clip": case.clip, "mode": case.mode,
                "runs_ms": times, "median_ms": median, "p90_ms": p90,
                "target_median_ms": case.median, "target_p90_ms": case.p90, "pass": pass,
            }));
        }
        let report = json!({
            "gate": "S", "model": model, "runs": runs, "idle_secs": opts.idle_secs,
            "idle_runs": opts.idle_runs, "cases": cases,
        });
        if let Some(path) = &opts.report {
            if let Err(e) = std::fs::write(path, serde_json::to_string_pretty(&report).unwrap()) {
                eprintln!("whisper-eval --speed: writing {}: {e}", path.display());
            }
        }
        i32::from(failed)
    }

    /// One dictation: keybind, the clip in real time, Enter; returns Enter to DraftDone (or to the
    /// first words).
    fn once(
        streamer: &mut Streamer,
        llm: &Arc<Queue>,
        case: &Case,
        samples: &[f32],
    ) -> anyhow::Result<Duration> {
        let events = streamer.events();
        // A clean slate: a second of silence closes anything left from the last run.
        streamer.push(&vec![0.0; 16_000]);
        std::thread::sleep(Duration::from_millis(1200));
        while events.try_recv().is_ok() {}

        let light = rewrite::is_light(case.mode);
        let mut input = RewriteInput {
            mode: case.mode.into(),
            rules: String::new(),
            comments: Vec::new(),
            context: None,
            dictation: String::new(),
            kind: if light { Kind::Basic } else { Kind::Mode },
        };
        // The keybind: the fixed prefix is prefilled, and light modes start cleaning segments.
        llm.prefill(&rewrite::build_prompt(&input).prefix);
        let llm_dyn: Arc<dyn Llm> = llm.clone();
        let segments = if light {
            Some(Segments::start(llm_dyn, input.clone())?)
        } else {
            None
        };
        let (mut done, mut partial) = (Vec::<String>::new(), String::new());
        let take = |ev: SpeechEvent, done: &mut Vec<String>, partial: &mut String| match ev {
            SpeechEvent::Partial { text } => *partial = text,
            SpeechEvent::Final { text, .. } => {
                if let Some(s) = &segments {
                    s.push(&text);
                }
                done.push(text);
                partial.clear();
            }
            _ => {}
        };
        let start = Instant::now();
        for (i, chunk) in samples.chunks(CHUNK).enumerate() {
            let due = start + Duration::from_millis(20 * i as u64);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            streamer.push(chunk);
            for ev in events.try_iter() {
                take(ev, &mut done, &mut partial);
            }
        }
        // The user reaches for Enter: what the streamer already finished is in.
        let settle = Instant::now() + Duration::from_millis(300);
        while let Ok(ev) = events.recv_timeout(settle.saturating_duration_since(Instant::now())) {
            take(ev, &mut done, &mut partial);
        }
        // Enter key-down: the clock starts here, so a step backlog the talking didn't cover counts
        // (decision 42; VB 18b H2).
        let t0 = Instant::now();
        streamer.push(&vec![0.0; FLUSH]);
        // As the session does: words still unfinished wait up to FINAL_WAIT for their Final.
        if !partial.trim().is_empty() {
            let due = t0 + FINAL_WAIT;
            while !partial.trim().is_empty() {
                match events.recv_timeout(due.saturating_duration_since(Instant::now())) {
                    Ok(ev) => take(ev, &mut done, &mut partial),
                    Err(_) => break,
                }
            }
        }
        if !partial.trim().is_empty() {
            if let Some(s) = &segments {
                s.push(&partial);
            }
            done.push(std::mem::take(&mut partial));
        }
        let transcript = done.join(" ");
        if let Some(s) = segments {
            if rewrite::fast_path(&transcript, &input.rules).is_some() {
                s.cancel();
                return Ok(t0.elapsed());
            }
            // Under the step start no step ran: the session drops the worker and makes one
            // streamed call (decision 47; CoS ruling on VB 18b M4), timed below.
            if transcript.split_whitespace().count() >= rewrite::SEGMENT_START_WORDS {
                s.finish()?;
                return Ok(t0.elapsed());
            }
            s.cancel();
        }
        input.dictation = transcript;
        let cancel = AtomicBool::new(false);
        let mut first: Option<Duration> = None;
        rewrite::draft(llm.as_ref(), &input, &cancel, &mut |_| {
            first.get_or_insert(t0.elapsed());
        })?;
        Ok(if case.first_words {
            first.unwrap_or_else(|| t0.elapsed())
        } else {
            t0.elapsed()
        })
    }

    /// A 16-bit PCM mono 16 kHz WAV's samples (the speech fixtures).
    fn read_wav(path: &Path) -> anyhow::Result<Vec<f32>> {
        let bytes = std::fs::read(path)?;
        anyhow::ensure!(
            bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
            "not a WAV file"
        );
        let mut at = 12;
        let (mut format_ok, mut data) = (false, None);
        while at + 8 <= bytes.len() {
            let id = &bytes[at..at + 4];
            let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
            if id == b"fmt " && body.len() >= 16 {
                let channels = u16::from_le_bytes([body[2], body[3]]);
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes([body[14], body[15]]);
                format_ok = channels == 1 && rate == 16_000 && bits == 16;
            } else if id == b"data" {
                data = Some(body);
            }
            at += 8 + len + (len & 1);
        }
        anyhow::ensure!(format_ok, "want 16 kHz mono 16-bit PCM");
        let data = data.context("no data chunk")?;
        Ok(data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect())
    }

    fn percentile(times: &[f64], q: f64) -> f64 {
        let mut t = times.to_vec();
        t.sort_by(|a, b| a.total_cmp(b));
        if t.is_empty() {
            return 0.0;
        }
        t[((t.len() - 1) as f64 * q).round() as usize]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn speed_fixtures_are_readable_16k_mono() {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/speech");
            for case in &CASES {
                let s = read_wav(&dir.join(format!("{}.wav", case.clip))).unwrap();
                assert!(s.len() > 16_000, "{} is under a second", case.clip);
            }
            let para = read_wav(&dir.join("speed-paragraph.wav")).unwrap();
            assert!(
                para.len() > 35 * 16_000,
                "the paragraph is about 45 s of speech"
            );
        }

        #[test]
        fn percentiles() {
            let t: Vec<f64> = (1..=10).map(f64::from).collect();
            assert_eq!(percentile(&t, 0.5), 6.0);
            assert_eq!(percentile(&t, 0.9), 9.0);
        }

        #[test]
        fn speed_flag_parses() {
            let o = parse_args(vec!["--speed".into(), "--runs".into(), "4".into()]).unwrap();
            assert!(o.speed && o.runs_set && o.runs == 4);
            assert_eq!(o.idle_secs, 600, "decision 42's 10 minutes by default");
            assert_eq!(o.idle_runs, 3, "the idle case fits a night");
            let o = parse_args(vec!["--speed".into(), "--idle-secs".into(), "0".into()]).unwrap();
            assert_eq!(o.idle_secs, 0);
            let o = parse_args(vec!["--speed".into(), "--idle-runs".into(), "1".into()]).unwrap();
            assert_eq!(o.idle_runs, 1);
        }

        /// Decision 42's idle case is there: a short basic sentence after 10 minutes, 0.8 s.
        #[test]
        fn the_idle_case_is_timed() {
            let idle: Vec<&Case> = CASES.iter().filter(|c| c.idle).collect();
            assert_eq!(idle.len(), 1);
            assert_eq!((idle[0].mode, idle[0].median), ("basic", Some(800)));
        }
    }
}
