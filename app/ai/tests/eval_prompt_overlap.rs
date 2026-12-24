//! An eval case the model has already read in its prompt proves nothing. So no eval case, test
//! fixture or live-test question may share six words in a row with any prompt.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const RUN: usize = 6;

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| wanted.contains(&e))
}

/// The words of a file as they would be said: case, punctuation, apostrophes and line breaks don't
/// count. A TOML comment is not part of a case.
fn words(path: &Path) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let toml = has_extension(path, &["toml"]);
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| !(toml && line.trim_start().starts_with('#')))
        .collect();
    kept.join(" ")
        .replace("\\n", " ")
        .replace("\\t", " ")
        .replace("\\r", " ")
        .replace(['\'', '\u{2019}'], "")
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect()
}

#[test]
fn no_eval_case_or_fixture_repeats_a_prompt() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let shown = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
            .replace('\\', "/")
    };

    let mut prompts = Vec::new();
    files(&root.join("src"), &mut prompts);
    files(&root.join("agent/src"), &mut prompts);
    prompts.retain(|p| {
        has_extension(p, &["md"]) && p.parent().is_some_and(|d| d.ends_with("prompts"))
    });
    assert!(prompts.len() >= 10, "{} prompts found", prompts.len());

    let mut in_prompts: HashMap<Vec<String>, String> = HashMap::new();
    for prompt in &prompts {
        for run in words(prompt).windows(RUN) {
            in_prompts.insert(run.to_vec(), shown(prompt));
        }
    }

    let mut cases = Vec::new();
    files(&root.join("evals"), &mut cases);
    files(&root.join("tests/fixtures"), &mut cases);
    cases.retain(|p| has_extension(p, &["toml", "md", "txt", "json", "jsonl"]));
    assert!(cases.len() >= 10, "{} case files found", cases.len());
    // The agent's questions to the real model.
    cases.push(root.join("agent/test/prompt-live.test.ts"));

    let mut repeated = Vec::new();
    for case in &cases {
        for run in words(case).windows(RUN) {
            if let Some(prompt) = in_prompts.get(run) {
                repeated.push(format!(
                    "{}: \"{}\" is in {prompt}",
                    shown(case),
                    run.join(" ")
                ));
            }
        }
    }
    repeated.sort();
    assert!(repeated.is_empty(), "\n{}", repeated.join("\n"));
}
