//! The local text model: launch setting, server and the one job queue.

pub(crate) mod client;
mod gguf;
mod models;
mod queue;
mod recorded;
mod server;

pub use client::MAX_REPLY_TOKENS;
pub use gguf::{names_a_drive, on_this_pc, read_gguf, Gguf, NOT_ON_THIS_PC};
pub use models::{Backend, Launcher, Models, Role, Router, Running, ServerLauncher};
pub use queue::Queue;
pub use recorded::{Recorded, Roles};
pub use server::{
    available_ram, server_exe, ModelFiles, ProcessMemory, Server, LLAMA_DIR, LLAMA_SERVER,
};

use crossbeam_channel::Receiver;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Starts child processes. The core implements it for its supervisor (job object, kill on close).
pub trait Spawner: Send + Sync {
    fn spawn(&self, cmd: std::process::Command) -> anyhow::Result<Box<dyn ChildHandle>>;
}

/// A started child process.
pub trait ChildHandle: Send {
    fn pid(&self) -> u32;
    fn kill(&mut self) -> anyhow::Result<()>;
    /// The exit code if the process has ended (a `try_wait`); `None` while it runs. The default
    /// never reports an exit, so a load that hangs is still caught by the health timeout.
    fn exited(&mut self) -> Option<i32> {
        None
    }
}

/// A prompt split so `prefix` (everything before the dictation) can be prefilled. The queue sends
/// `prefix` as the system message and `suffix` as the user message; the server applies the model's
/// chat template, so neither holds template tokens.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Prompt {
    pub prefix: String,
    pub suffix: String,
}

/// How a request samples (decision 43): every request sends its own temperature, so nothing
/// depends on the server's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sampling {
    /// The light edit (basic, AI prompt, segment steps): steady from run to run.
    Light,
    /// Styled modes, comment rewrites, the rulesheet and meeting summaries.
    #[default]
    Styled,
}

/// The temperature for each kind of request (decision 43: 0.2 and 0.8, the value behind the
/// results the user liked). `recorded.toml` may override them per model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Temperatures {
    pub light: f32,
    pub styled: f32,
}

impl Default for Temperatures {
    fn default() -> Temperatures {
        Temperatures {
            light: 0.2,
            styled: 0.8,
        }
    }
}

impl Temperatures {
    pub fn of(&self, sampling: Sampling) -> f32 {
        match sampling {
            Sampling::Light => self.light,
            Sampling::Styled => self.styled,
        }
    }
}

/// Queue order: dictation first; dictation cancels lower work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Dictation,
    Meeting,
    Rulesheet,
}

/// How a job ended. Read it with `JobHandle::outcome` once the token channel has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The whole reply came.
    Done,
    /// The reply was cut at its cap (`MAX_REPLY_TOKENS`, or a capped submit's): a Dictation job's
    /// tokens so far were sent, a Meeting reply was sent as far as it came (LF-M1), and a Rulesheet
    /// reply was dropped.
    Truncated,
    /// A Meeting chunk that rode in a later job's request; the later handle gets the reply.
    Merged,
    /// The caller cancelled it.
    Cancelled,
    /// The request failed (server down or loading, an error event, a stream cut short, or the queue
    /// stopped). Any tokens already sent are not a whole reply.
    Failed(String),
}

/// A running job: streamed tokens, a cancel flag, and how it ended. The token channel closes when
/// the job ends; its outcome follows.
pub struct JobHandle {
    pub tokens: Receiver<String>,
    pub cancel: Arc<AtomicBool>,
    pub outcome: Receiver<Outcome>,
}

impl JobHandle {
    /// A handle whose job ends `Done` when its tokens end (for fakes and simple callers).
    pub fn done(tokens: Receiver<String>, cancel: Arc<AtomicBool>) -> JobHandle {
        let (tx, outcome) = crossbeam_channel::bounded(1);
        let _ = tx.send(Outcome::Done);
        JobHandle {
            tokens,
            cancel,
            outcome,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// How the job ended, waiting for it if needed. A job the queue dropped reports `Failed`.
    pub fn outcome(&self) -> Outcome {
        self.outcome
            .recv()
            .unwrap_or_else(|_| Outcome::Failed("the text model queue stopped".into()))
    }
}

/// The text model as the rest of the code sees it; tests use a scripted fake.
pub trait Llm: Send + Sync {
    fn submit(&self, prompt: Prompt, prio: Priority) -> JobHandle;
    fn prefill(&self, prefix: &str);

    /// `submit` with a merge key (the meeting id). The queue merges waiting Meeting jobs only when
    /// they carry the same key, so two meetings' text never mixes (VB M2); a plain `submit` never
    /// merges. Fakes may keep the default, which ignores the key.
    fn submit_keyed(&self, prompt: Prompt, prio: Priority, merge_key: &str) -> JobHandle {
        let _ = merge_key;
        self.submit(prompt, prio)
    }

    /// `submit_keyed` with its own reply cap (LF-M1: the final meeting summary asks for more than
    /// `MAX_REPLY_TOKENS`). Fakes may keep the default, which ignores the cap.
    fn submit_keyed_capped(
        &self,
        prompt: Prompt,
        prio: Priority,
        merge_key: &str,
        max_tokens: u32,
    ) -> JobHandle {
        let _ = max_tokens;
        self.submit_keyed(prompt, prio, merge_key)
    }

    /// `submit` with how to sample (decision 43). A plain `submit` is `Sampling::Styled`. Fakes
    /// may keep the default, which ignores it.
    fn submit_sampled(&self, prompt: Prompt, prio: Priority, sampling: Sampling) -> JobHandle {
        let _ = sampling;
        self.submit(prompt, prio)
    }
}

/// Whether `url` points at this machine only (127.0.0.1, ::1 or localhost). The replay tools send
/// recorded words to their `--server`, so they refuse anything else (VB, #67.3).
pub fn is_loopback_url(url: &str) -> bool {
    let Some(rest) = url.split_once("://").map(|(_, r)| r) else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // No user info: "http://127.0.0.1@evil.example" must not pass.
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

#[cfg(test)]
mod loopback_tests {
    use super::is_loopback_url;

    #[test]
    fn only_this_machine_is_loopback() {
        for ok in [
            "http://127.0.0.1:8080",
            "http://localhost:8080/v1",
            "http://[::1]:8080",
            "http://LOCALHOST",
        ] {
            assert!(is_loopback_url(ok), "{ok}");
        }
        for no in [
            "http://192.168.1.5:8080",
            "http://127.0.0.1.evil.example",
            "http://127.0.0.1@evil.example",
            "https://example.com",
            "127.0.0.1:8080",
            "http://[::2]:80",
        ] {
            assert!(!is_loopback_url(no), "{no}");
        }
    }
}
