//! The sidecar's stdio protocol: one JSON object per line. The schema and fixtures are owned by
//! the sidecar (`app/ai/agent/protocol/`); these types follow them and the tests read the fixtures.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ipc::agent::{DashboardOp, PageInfo, Shortcut};

/// d264 chat: one earlier turn of a thread, the user's message and how its job ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryTurn {
    pub user: String,
    /// True only for words the user typed or said themselves; false for a scheduled or block job, and
    /// when unsure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<bool>,
    /// The job's final answer, else why it failed or stopped.
    pub answer: String,
    /// "done", "failed", "stopped" or "declined".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ending: Option<String>,
    /// C2: what the job did: every step for the job being answered, the declined ones for older jobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<HistoryStep>,
}

/// One step of an earlier job, as replayed. All of it is page data to the model, never the user's words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStep {
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

/// agent-12 CL-6: a lesson sent with a job. A hint, data to the model, never the user's words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonHint {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    pub problem: String,
    pub cause: String,
    pub worked: String,
}

/// Core to sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToSidecar {
    Job {
        id: String,
        text: String,
        shortcuts: Vec<Shortcut>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_session: Option<String>,
        /// vc-t6-32-M3: what is left of today's spend cap (US dollars); each run of the job passes it
        /// to the SDK as maxBudgetUsd, and 0 stops the job before any run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        budget_usd: Option<f64>,
        /// d264 chat: the thread's earlier turns, oldest first, its own field and never part of `text` (vb-d264chat-M1).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        history: Vec<HistoryTurn>,
        /// d264 chat: older turns were left out of `history` to fit its cap.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        history_cut: bool,
        /// agent-12 CL-6: the lessons that fit this job.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        lessons: Vec<LessonHint>,
    },
    Approval {
        request_id: String,
        allow: bool,
    },
    Cancel {
        id: String,
    },
    OpResult {
        op_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_id: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab_id: Option<i64>,
    },
    ToolResult {
        call_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Sidecar to core.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromSidecar {
    Session {
        job: String,
        session_id: String,
    },
    ApprovalRequest {
        request_id: String,
        job: String,
        tool: String,
        input: Value,
        summary: String,
        /// t8-vf-90: the whole action, escaped, never cut (the summary is one capped line).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// t6-26 G12: the element a browser action targets, `{role, name, label?}`, or "unknown".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        element: Option<Value>,
        /// t6-26 G12: the page it is on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<PageInfo>,
        /// t6-26 G12: it could send, pay, post or delete, or its element is unknown.
        #[serde(default)]
        risky: bool,
        /// t6-27 G15: "script" for a page script.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        /// t6-27 G15: a page script's code, escaped and capped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// t6-32 (decision 71): the class of action that made the gate ask ("sends to people"...).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
    },
    Log {
        job: String,
        text: String,
    },
    Op {
        op_id: String,
        job: String,
        op: DashboardOp,
        #[serde(default)]
        request_id: Option<String>,
    },
    ToolCall {
        call_id: String,
        job: String,
        tool: String,
        input: Value,
        #[serde(default)]
        request_id: Option<String>,
    },
    Done {
        job: String,
        result: String,
    },
    Error {
        job: String,
        message: String,
    },
    /// vb-b4-L1 (b): a spending limit stopped `job`, but its session couldn't be kept for
    /// "Continue?" (main.ts `writeKept`). Sent just before the job's error.
    NotKept {
        job: String,
    },
    /// t6-31 (decision 70): one step of the job's timeline.
    Step {
        job: String,
        step: super::steps::StepIn,
    },
    /// t6-26 G7: one SDK run's cost (the SDK's own total_cost_usd) and tokens.
    Cost {
        job: String,
        cost_usd: f64,
        input_tokens: u64,
        output_tokens: u64,
    },
}

/// The longest line the core reads from the sidecar; a longer one is dropped, not buffered forever.
pub const MAX_LINE: usize = 1024 * 1024;

/// Parses one stdout line. Blank and non-JSON lines are `None` (the SDK or Node may print noise).
pub fn parse_line(line: &str) -> Option<FromSidecar> {
    let line = line.trim();
    if line.is_empty() || line.len() > MAX_LINE || !line.starts_with('{') {
        return None;
    }
    serde_json::from_str(line).ok()
}

/// One stdin line, newline included.
pub fn encode(msg: &ToSidecar) -> String {
    // serde_json escapes newlines inside strings, so a message is always one line.
    let mut line = serde_json::to_string(msg).expect("protocol messages serialize");
    line.push('\n');
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn fixtures() -> Vec<(String, Value)> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../ai/agent/protocol/fixtures");
        let mut out = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap() {
            let path = e.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            out.push((name, v));
        }
        assert!(out.len() >= 10, "fixtures missing from {}", dir.display());
        out
    }

    /// Every fixture parses in its own direction, and core messages serialize back to the fixture.
    #[test]
    fn protocol_fixtures_round_trip() {
        for (name, v) in fixtures() {
            if name.starts_with("core-") {
                let msg: ToSidecar =
                    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(serde_json::to_value(&msg).unwrap(), v, "{name}");
            } else if name.starts_with("sidecar-") {
                let line = serde_json::to_string(&v).unwrap();
                assert!(parse_line(&line).is_some(), "{name} did not parse");
            }
        }
    }

    /// The approval fixture's `detail` reaches the core (serde would drop an unknown field silently).
    #[test]
    fn approval_detail_parses() {
        let (_, v) = fixtures()
            .into_iter()
            .find(|(n, _)| n == "sidecar-approval-request.json")
            .unwrap();
        match parse_line(&v.to_string()) {
            Some(FromSidecar::ApprovalRequest { detail, .. }) => {
                assert_eq!(detail.as_deref(), v["detail"].as_str())
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn noise_lines_are_skipped() {
        assert_eq!(parse_line(""), None);
        assert_eq!(
            parse_line("(node:123) ExperimentalWarning: something"),
            None
        );
        assert_eq!(parse_line(r#"{"type":"nope"}"#), None);
        assert_eq!(
            parse_line(r#" {"type":"log","job":"j1","text":"hi"} "#),
            Some(FromSidecar::Log {
                job: "j1".into(),
                text: "hi".into()
            })
        );
        assert_eq!(
            parse_line(&format!(
                r#"{{"type":"log","job":"j1","text":"{}"}}"#,
                "a".repeat(MAX_LINE)
            )),
            None
        );
    }

    #[test]
    fn encode_is_one_line() {
        let line = encode(&ToSidecar::Job {
            id: "j1".into(),
            text: "line one\nline two".into(),
            shortcuts: vec![],
            resume_session: None,
            budget_usd: None,
            history: vec![],
            history_cut: false,
            lessons: vec![],
        });
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        let v: Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(
            v,
            json!({"type": "job", "id": "j1", "text": "line one\nline two", "shortcuts": []})
        );
    }

    /// agent-12 CL-6: a job's lessons are its own field, left out when there are none.
    #[test]
    fn a_jobs_lessons_go_as_their_own_field_only_when_there_are_some() {
        let job = |lessons| ToSidecar::Job {
            id: "j1".into(),
            text: "t".into(),
            shortcuts: vec![],
            resume_session: None,
            budget_usd: None,
            history: vec![],
            history_cut: false,
            lessons,
        };
        let hint = LessonHint {
            id: 3,
            site: Some("shop.example".into()),
            shortcut: None,
            problem: "p".into(),
            cause: "c".into(),
            worked: "w".into(),
        };
        assert_eq!(
            serde_json::to_value(job(vec![hint])).unwrap()["lessons"],
            serde_json::json!([{"id": 3, "site": "shop.example", "problem": "p", "cause": "c", "worked": "w"}])
        );
        assert!(serde_json::to_value(job(vec![]))
            .unwrap()
            .get("lessons")
            .is_none());
    }
}
