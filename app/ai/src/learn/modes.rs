//! Naming the mode a spoken context asks for. Creating a new mode is the core's job (`Db::ensure_mode`).

use super::reply;
use crate::llm::{Llm, Priority, Prompt};
use anyhow::bail;
use std::time::Duration;

const INSTRUCTIONS: &str = include_str!("prompts/mode_from_context.md");
/// A new mode's name has at most this many words.
const MAX_WORDS: usize = 3;
/// Words that mean the model answered with a sentence, not a name.
const NOT_A_NAME: [&str; 12] = [
    "the", "a", "an", "is", "mode", "this", "it", "for", "to", "my", "i", "should",
];
/// It runs while the user waits on the overlay.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The mode name the context asks for: a known mode (in its stored spelling) or a new name.
pub fn mode_from_context(llm: &dyn Llm, context: &str, known: &[String]) -> anyhow::Result<String> {
    mode_within(llm, context, known, TIMEOUT)
}

fn mode_within(
    llm: &dyn Llm,
    context: &str,
    known: &[String],
    limit: Duration,
) -> anyhow::Result<String> {
    let suffix = format!(
        "Known modes: {}\n\nThe user is writing: {}",
        known.join(", "),
        context.trim()
    );
    let prompt = Prompt {
        prefix: INSTRUCTIONS.trim().to_string(),
        suffix,
    };
    let answer = reply(llm.submit(prompt, Priority::Dictation), limit)?;
    let first = answer
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let words: Vec<String> = first
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        bail!("the model gave no mode name");
    }
    // A known mode named anywhere in the answer wins ("The mode is email.", "emails"); the longest
    // name first, so "chill message" beats a shorter one inside it.
    let mut by_length: Vec<&String> = known.iter().collect();
    by_length.sort_by_key(|k| std::cmp::Reverse(k.len()));
    let spoken = words.join(" ");
    for k in by_length {
        let name = k.to_lowercase();
        if contains_words(&spoken, &name) || contains_words(&spoken, &format!("{name}s")) {
            return Ok(k.clone());
        }
    }
    if words.len() > MAX_WORDS || words.iter().any(|w| NOT_A_NAME.contains(&w.as_str())) {
        bail!("the model's answer is not a mode name: {first:?}");
    }
    Ok(spoken)
}

/// Whether the space-separated `name` appears in `spoken` as whole words.
fn contains_words(spoken: &str, name: &str) -> bool {
    format!(" {spoken} ").contains(&format!(" {name} "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::JobHandle;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    /// Never answers: the channel stays open.
    struct Silent(Mutex<Vec<crossbeam_channel::Sender<String>>>);

    impl Llm for Silent {
        fn submit(&self, _: Prompt, _: Priority) -> JobHandle {
            let (tx, rx) = crossbeam_channel::unbounded();
            self.0.lock().unwrap().push(tx);
            JobHandle::done(rx, Arc::new(AtomicBool::new(false)))
        }
        fn prefill(&self, _: &str) {}
    }

    // t6-vf-13: a model that never answers can't hang the overlay.
    #[test]
    fn times_out() {
        let llm = Silent(Mutex::new(Vec::new()));
        let err = mode_within(
            &llm,
            "an email",
            &["email".into()],
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(err.to_string().contains("did not answer"), "{err}");
    }
}
