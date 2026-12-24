//! vc-hunt-H6: what a job leaves in the sidecar's folders under `<data>/agent` (main.ts): its saved
//! session (`config/projects/<dir>/<session>.jsonl`, the transcript with screenshots inline, and the
//! `<session>` folder of image files), its cost total (`cost/<session>.json`) and its saved requests
//! (`pending/<id>.json`, each naming its job), and the mark of a session kept for "Continue?"
//! (`kept/<job>.json`, vb-hunt-a-M1). The sidecar deletes them at a job's end; the core
//! deletes them when a job ends without that step (no sidecar runs it, or its rows are deleted).

use serde_json::Value;
use std::io::ErrorKind;
use std::path::Path;

/// The sidecar's own test for a session id (main.ts `sessionOk`), so no other path is ever named.
fn session_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The sidecar's own test for a job id in a file name (main.ts `keptPath`).
fn job_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Removes one file or folder (a link itself, never what it points to); true when none of it is left.
fn remove(p: &Path) -> bool {
    let done = match std::fs::symlink_metadata(p) {
        Err(e) => return e.kind() == ErrorKind::NotFound,
        Ok(m) if m.file_type().is_symlink() => {
            std::fs::remove_file(p).or_else(|_| std::fs::remove_dir(p))
        }
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
    };
    match done {
        Ok(()) => true,
        Err(e) => e.kind() == ErrorKind::NotFound,
    }
}

/// Deletes the saved requests that name `job`. One that can't be read is left to the sidecar's
/// sweep (a day old); true when every one of the job's was deleted.
fn drop_requests(pending: &Path, job: &str) -> bool {
    let Ok(files) = std::fs::read_dir(pending) else {
        return true;
    };
    let mut gone = true;
    for f in files.flatten() {
        let p = f.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let names_job = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| v["job"].as_str() == Some(job));
        if names_job {
            gone &= remove(&p);
        }
    }
    gone
}

/// Deletes everything `job` left (with its session's files when it had one); false when something
/// couldn't be deleted now. A session not all gone is marked in `forget/` (main.ts `forgetDir`), so
/// the sidecar deletes it again at its next start.
pub fn drop_job(data: &Path, job: &str, session: Option<&str>) -> bool {
    let agent = data.join("agent");
    let mut gone = drop_requests(&agent.join("pending"), job);
    // vb-hunt-a-M1: the mark of a session kept for "Continue?" (main.ts keptPath).
    if job_ok(job) {
        gone &= remove(&agent.join("kept").join(format!("{job}.json")));
    }
    if let Some(s) = session {
        gone &= drop_session(data, s);
    }
    gone
}

/// Deletes one saved session: its transcript, its folder of image files, its cost total and the
/// block versions its agent read; false when something couldn't be deleted now, and then it is
/// marked in `forget/` for the sidecar's next start. vb-b4: also a job's earlier session, when a run
/// queued again starts a new one.
pub fn drop_session(data: &Path, s: &str) -> bool {
    if !session_ok(s) {
        return true;
    }
    let agent = data.join("agent");
    let mut all = match std::fs::read_dir(agent.join("config").join("projects")) {
        Ok(dirs) => dirs.flatten().fold(true, |all, d| {
            let d = d.path();
            let a = remove(&d.join(format!("{s}.jsonl")));
            let b = remove(&d.join(s));
            all && a && b
        }),
        Err(e) => e.kind() == ErrorKind::NotFound,
    };
    all &= remove(&agent.join("cost").join(format!("{s}.json")));
    // vb-b4-M4: the block versions its agent read (main.ts versionsPath).
    all &= remove(&agent.join("versions").join(format!("{s}.json")));
    if !all {
        forget(data, s);
    }
    all
}

/// Marks saved session `s` in `forget/`, so the sidecar deletes it at its next start (main.ts
/// `forgetDir`).
pub fn forget(data: &Path, s: &str) {
    if !session_ok(s) {
        return;
    }
    let forget = data.join("agent").join("forget");
    if let Err(e) =
        std::fs::create_dir_all(&forget).and_then(|()| std::fs::write(forget.join(s), ""))
    {
        log::warn!("agent: marking a saved session for a later delete failed: {e}");
    }
}

/// A call in a saved session that never got its result.
#[derive(Debug, Clone, PartialEq)]
pub struct Unfinished {
    pub id: String,
    pub tool: String,
    pub input: Value,
}

/// d186 (a-H1 limit): the session's last call with no result: the app stopped while it ran, so
/// nobody can tell whether it happened. None when every call finished, or no session is saved.
pub fn unfinished_call(data: &Path, session: &str) -> Option<Unfinished> {
    if !session_ok(session) {
        return None;
    }
    let projects = data.join("agent").join("config").join("projects");
    let mut last = None;
    for d in std::fs::read_dir(projects).ok()?.flatten() {
        let Ok(text) = std::fs::read_to_string(d.path().join(format!("{session}.jsonl"))) else {
            continue;
        };
        let mut calls: Vec<Unfinished> = Vec::new();
        let mut done = std::collections::HashSet::new();
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(blocks) = v["message"]["content"].as_array() else {
                continue;
            };
            for b in blocks {
                match b["type"].as_str() {
                    Some("tool_use") => {
                        if let (Some(id), Some(tool)) = (b["id"].as_str(), b["name"].as_str()) {
                            calls.push(Unfinished {
                                id: id.to_string(),
                                tool: tool.to_string(),
                                input: b["input"].clone(),
                            });
                        }
                    }
                    Some("tool_result") => {
                        if let Some(id) = b["tool_use_id"].as_str() {
                            done.insert(id.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(c) = calls.into_iter().rev().find(|c| !done.contains(&c.id)) {
            last = Some(c);
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a session id the sidecar itself would accept names a path.
    #[test]
    fn only_a_plain_session_id_names_a_path() {
        assert!(session_ok("9e33d87c-5a82-49dd-a0c7-1a5619219170"));
        for bad in [
            "",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "C:x",
            "a.jsonl",
            "a".repeat(201).as_str(),
        ] {
            assert!(!session_ok(bad), "{bad}");
        }
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside.jsonl");
        std::fs::write(&outside, "x").unwrap();
        let projects = d.path().join("data/agent/config/projects/p");
        std::fs::create_dir_all(&projects).unwrap();
        assert!(drop_job(
            &d.path().join("data"),
            "j",
            Some("../../../../../outside")
        ));
        assert!(outside.exists());
    }
}
