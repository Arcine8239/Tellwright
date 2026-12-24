//! A live miss, captured (decision 67 point 3): one dictation's record, written by the app only under
//! the `debug_mode` setting (off by default, never turned on for the user; the Orchestrator's test
//! instance only), as one local JSON file under the data folder's `debug\`, deleted after 7 days.
//! `whisper-eval --replay <file>` runs its exact prompt and input again.
//!
//! It holds the words heard and the draft, so it is local only and never logged.

use super::{Kind, RewriteInput};
use crate::llm::{Prompt, Sampling};
use crate::store::Comment;
use anyhow::Context;
use serde::{Deserialize, Serialize};

/// The capture format's version (a replay refuses others).
pub const VERSION: u32 = 1;

/// One dictation's record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Capture {
    pub version: u32,
    /// When the draft was done (RFC 3339, UTC).
    pub at: String,
    /// The app's version and build.
    pub build: String,
    /// The dictation text model (a manifest name).
    pub model: Option<String>,
    /// The words as heard, Final by Final, after the user's words fixed them (the raw ASR text).
    pub segments: Vec<String>,
    /// The final pass's words, when they replaced the live words (decision 78 h).
    pub pass: Option<String>,
    /// What the rewrite was given.
    pub input: CapturedInput,
    /// The prompts as `rewrite::draft` sends them; empty when the fast path made the draft.
    pub prompts: Vec<CapturedPrompt>,
    /// "light" or "styled" (decision 43).
    pub sampling: String,
    /// The light edit's segment steps made the draft (a replay rebuilds them from `segments`).
    pub stepped: bool,
    /// What the draft came out as, and the meaning check on it.
    pub draft: String,
    pub missing: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedInput {
    pub mode: String,
    pub rules: String,
    pub comments: Vec<CapturedComment>,
    pub context: Option<String>,
    pub dictation: String,
    pub kind: CapturedKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedComment {
    /// RFC 3339.
    pub at: String,
    pub draft: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum CapturedKind {
    Basic,
    Mode,
    Comment { draft: String, comment: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapturedPrompt {
    pub prefix: String,
    pub suffix: String,
}

impl From<&RewriteInput> for CapturedInput {
    fn from(i: &RewriteInput) -> CapturedInput {
        CapturedInput {
            mode: i.mode.clone(),
            rules: i.rules.clone(),
            comments: i
                .comments
                .iter()
                .map(|c| CapturedComment {
                    at: c.at.to_rfc3339(),
                    draft: c.draft.clone(),
                    text: c.text.clone(),
                })
                .collect(),
            context: i.context.clone(),
            dictation: i.dictation.clone(),
            kind: match &i.kind {
                Kind::Basic => CapturedKind::Basic,
                Kind::Mode => CapturedKind::Mode,
                Kind::Comment { draft, comment } => CapturedKind::Comment {
                    draft: draft.clone(),
                    comment: comment.clone(),
                },
            },
        }
    }
}

impl CapturedInput {
    /// The rewrite input again, as the app gave it.
    pub fn to_input(&self) -> anyhow::Result<RewriteInput> {
        let comments = self
            .comments
            .iter()
            .map(|c| {
                Ok(Comment {
                    at: chrono::DateTime::parse_from_rfc3339(&c.at)
                        .with_context(|| format!("a comment's time {:?}", c.at))?
                        .with_timezone(&chrono::Utc),
                    draft: c.draft.clone(),
                    text: c.text.clone(),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        Ok(RewriteInput {
            mode: self.mode.clone(),
            rules: self.rules.clone(),
            comments,
            context: self.context.clone(),
            dictation: self.dictation.clone(),
            kind: match &self.kind {
                CapturedKind::Basic => Kind::Basic,
                CapturedKind::Mode => Kind::Mode,
                CapturedKind::Comment { draft, comment } => Kind::Comment {
                    draft: draft.clone(),
                    comment: comment.clone(),
                },
            },
        })
    }
}

impl From<&Prompt> for CapturedPrompt {
    fn from(p: &Prompt) -> CapturedPrompt {
        CapturedPrompt {
            prefix: p.prefix.clone(),
            suffix: p.suffix.clone(),
        }
    }
}

impl CapturedPrompt {
    pub fn to_prompt(&self) -> Prompt {
        Prompt {
            prefix: self.prefix.clone(),
            suffix: self.suffix.clone(),
        }
    }
}

/// "light" or "styled".
pub fn sampling_name(s: Sampling) -> &'static str {
    match s {
        Sampling::Light => "light",
        Sampling::Styled => "styled",
    }
}

pub fn sampling_from(name: &str) -> anyhow::Result<Sampling> {
    match name {
        "light" => Ok(Sampling::Light),
        "styled" => Ok(Sampling::Styled),
        other => anyhow::bail!("unknown sampling {other:?}"),
    }
}

impl Capture {
    /// Reads a capture file, refusing another format version.
    pub fn read(path: &std::path::Path) -> anyhow::Result<Capture> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let c: Capture = serde_json::from_str(&text)
            .with_context(|| format!("{} is not a dictation capture", path.display()))?;
        anyhow::ensure!(
            c.version == VERSION,
            "{} is capture version {}, this build reads {VERSION}",
            path.display(),
            c.version
        );
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn an_input_survives_the_capture_round_trip() {
        let input = RewriteInput {
            mode: "email".into(),
            rules: "Rules.".into(),
            comments: vec![Comment {
                at: chrono::Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap(),
                draft: "a draft".into(),
                text: "shorter".into(),
            }],
            context: Some("to my boss".into()),
            dictation: "hello there".into(),
            kind: Kind::Comment {
                draft: "d".into(),
                comment: "c".into(),
            },
        };
        let captured = CapturedInput::from(&input);
        let json = serde_json::to_string(&captured).unwrap();
        let back: CapturedInput = serde_json::from_str(&json).unwrap();
        assert_eq!(back.to_input().unwrap(), input);
        assert_eq!(
            sampling_from(sampling_name(Sampling::Light)).unwrap(),
            Sampling::Light
        );
        assert!(sampling_from("hot").is_err());
    }

    #[test]
    fn another_version_is_refused() {
        let dir = std::env::temp_dir().join(format!("capture-v-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("c.json");
        let c = Capture {
            version: VERSION + 1,
            at: String::new(),
            build: String::new(),
            model: None,
            segments: vec![],
            pass: None,
            input: CapturedInput::from(&RewriteInput {
                mode: "basic".into(),
                rules: String::new(),
                comments: vec![],
                context: None,
                dictation: String::new(),
                kind: Kind::Basic,
            }),
            prompts: vec![],
            sampling: "light".into(),
            stepped: false,
            draft: String::new(),
            missing: serde_json::Value::Null,
        };
        std::fs::write(&path, serde_json::to_string(&c).unwrap()).unwrap();
        assert!(Capture::read(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
