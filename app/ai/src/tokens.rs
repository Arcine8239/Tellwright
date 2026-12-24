//! Token counts for prompt budgets (the recorded ctx_size is 8192, 4096 the least that passes; dictation prompts stay at or under about 2000).

/// A conservative token estimate: one token per 3 characters, rounded up. English text runs
/// about 4 characters per Gemma token, so this over-counts and budgets stay safe.
// shortcut: character estimate, not Gemma's tokenizer; upgrade to llama-server /tokenize if budgets prove too tight.
pub fn estimate(text: &str) -> usize {
    text.chars().count().div_ceil(3)
}

#[cfg(test)]
mod tests {
    #[test]
    fn estimate_rounds_up() {
        assert_eq!(super::estimate(""), 0);
        assert_eq!(super::estimate("abcd"), 2);
        assert_eq!(super::estimate("héllo!"), 2);
    }
}

// t6-vf-06: the module's budget comment names the context size the app records, not the minimum that passes.
#[cfg(test)]
mod comment_tests {
    #[test]
    fn the_budget_comment_names_the_recorded_context_size() {
        let recorded = include_str!("../models/recorded.toml");
        let ctx = recorded
            .lines()
            .find_map(|l| l.trim().strip_prefix("ctx_size = "))
            .expect("recorded.toml has a ctx_size")
            .trim();
        let first = include_str!("tokens.rs").lines().next().unwrap();
        assert!(
            first.contains(ctx),
            "the first line says {first:?}, the recorded ctx_size is {ctx}"
        );
    }
}
