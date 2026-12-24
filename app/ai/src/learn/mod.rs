//! Learning from comments: the weekly rulesheet job and new modes.

mod condense;
mod modes;

pub use condense::{condense_week, fold, Fold, MAX_RULES_TOKENS};
pub use modes::mode_from_context;

use crate::llm::{JobHandle, Outcome};
use anyhow::bail;
use crossbeam_channel::RecvTimeoutError;
use std::time::{Duration, Instant};

/// What the weekly job did to the mode's rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleChange {
    Unchanged,
    Updated { rulesheet: String },
}

/// The model's whole reply; an error if the job failed or was cut, or (cancelling it) if it takes
/// longer than `limit`.
fn reply(job: JobHandle, limit: Duration) -> anyhow::Result<String> {
    let deadline = Instant::now() + limit;
    let mut text = String::new();
    loop {
        match job
            .tokens
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(t) => text.push_str(&t),
            // How the job ended (VB H2): only a Done reply is whole.
            Err(RecvTimeoutError::Disconnected) => {
                return match job.outcome() {
                    Outcome::Done => Ok(text),
                    Outcome::Failed(why) => bail!("the text model failed: {why}"),
                    other => bail!("the text model's reply is not whole ({other:?})"),
                };
            }
            Err(RecvTimeoutError::Timeout) => {
                job.cancel();
                bail!("the text model did not answer within {} s", limit.as_secs());
            }
        }
    }
}
