//! D1-LLM model suite: the real llama-server and text model from models_dir(), launched from the
//! recorded setting. Run with `--features model-tests` under locks/model.
#![cfg(feature = "model-tests")]

use std::process::{Child, Command};
use std::time::{Duration, Instant};
use whisper_ai::llm::{
    ChildHandle, Llm, ModelFiles, Priority, Prompt, Queue, Recorded, Server, Spawner,
};
use whisper_ai::models::models_dir;

/// A plain spawner for the test (the app uses the core's supervisor, which also kills on exit).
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
        Ok(Box::new(PlainChild(cmd.spawn()?)))
    }
}

#[test]
fn real_model_streams() {
    let r = Recorded::load().unwrap();
    let load = Instant::now();
    let server = Server::start(&r, &models_dir(), &Plain).expect("llama-server starts");
    while !server.ready() {
        assert!(
            load.elapsed() < Duration::from_secs(180),
            "llama-server not ready after 180 s"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    println!("ready after {:.1} s", load.elapsed().as_secs_f32());
    let q = Queue::from_recorded(server.url(), &r);

    let prompt = Prompt {
        prefix: "You turn the user's dictated speech into clean written text. Output only the rewritten text.".into(),
        suffix: "um so can you uh send me the report by Friday you know the one with the March numbers".into(),
    };
    let start = Instant::now();
    let job = q.submit(prompt, Priority::Dictation);
    let first = job
        .tokens
        .recv_timeout(Duration::from_secs(30))
        .expect("a first token");
    let ttft = start.elapsed();
    let text: String = std::iter::once(first).chain(job.tokens.iter()).collect();
    let total = start.elapsed();
    println!(
        "first token {:.2} s, total {:.2} s: {text:?}",
        ttft.as_secs_f32(),
        total.as_secs_f32()
    );
    assert!(!text.trim().is_empty());
    assert!(
        total < Duration::from_secs(3),
        "short rewrite took {total:?} (target 3 s)"
    );

    // Privacy (VB): llama-server's log never holds the prompt or the dictated words.
    drop(q);
    drop(server);
    let log_path = ModelFiles::recorded(&r, &models_dir()).unwrap().log_path();
    let log = std::fs::read_to_string(&log_path).expect("llama-server's log");
    for phrase in ["March numbers", "report by Friday", "dictated speech"] {
        assert!(
            !log.contains(phrase),
            "{phrase:?} is in {}",
            log_path.display()
        );
    }
}
