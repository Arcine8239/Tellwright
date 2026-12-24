use chrono::{DateTime, Utc};

/// One user comment on a rewrite draft, kept per mode so rewriting can learn from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub at: DateTime<Utc>,
    pub draft: String,
    pub text: String,
}

/// Storage the AI layer needs. The core implements it over its database.
pub trait Store: Send + Sync {
    fn comments(&self, mode: &str) -> anyhow::Result<Vec<Comment>>;
    fn add_comment(&self, mode: &str, c: Comment) -> anyhow::Result<()>;
    fn rulesheet(&self, mode: &str) -> anyhow::Result<String>;
    fn set_rulesheet(&self, mode: &str, text: &str) -> anyhow::Result<()>;
}
