//! Decision 162: removing the old speech engine deletes none of the user's files. The GGUF models
//! it downloaded and its models folder stay where they are; the release notes tell the user about
//! them. So no code path in the core removes a model file or the models folder: no file or folder
//! removal in `src/` (outside its tests) sits within 20 lines of a model path.

use std::path::{Path, PathBuf};

const MODEL_MARKS: [&str; 7] = [
    "gguf",
    "models_dir",
    "model_path",
    "\"models\"",
    "transcribe",
    "huggingface",
    "hf_home",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every file or folder removal in `text` with a model path in the 20 lines up to it, as
/// "name:line near [marks]". Lines in the file's tests module are left out: its temporary files
/// aren't the user's.
fn removals_near_models(name: &str, text: &str) -> Vec<String> {
    let lines = without_tests_module(text);
    let mut found = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !(line.contains("remove_file") || line.contains("remove_dir")) {
            continue;
        }
        let near = lines[i.saturating_sub(20)..=i].join("\n").to_lowercase();
        let marks: Vec<&str> = MODEL_MARKS
            .into_iter()
            .filter(|m| near.contains(m))
            .collect();
        if !marks.is_empty() {
            found.push(format!("{name}:{} near {marks:?}", i + 1));
        }
    }
    found
}

/// The file's lines with an inline `#[cfg(test)] mod name { ... }` blanked out (attributes, the
/// module and its body), so line numbers stay the same. Any other `#[cfg(test)]` item (a field, a
/// fn, a `mod tests;` declared in another file) is left as it is, and so is the code around it.
fn without_tests_module(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        if !lines[i].trim_start().starts_with("#[cfg(test)]") {
            i += 1;
            continue;
        }
        // The item the attribute is on: the rest of its line, or the next line that isn't another
        // attribute.
        let mut item = i;
        let rest = lines[i].trim_start()["#[cfg(test)]".len()..].trim();
        if rest.is_empty() {
            item += 1;
            while item < lines.len() && lines[item].trim_start().starts_with("#[") {
                item += 1;
            }
        }
        let head = if item == i {
            rest
        } else {
            lines.get(item).map_or("", |l| l.trim())
        };
        let is_module = head.split_whitespace().find(|w| !w.starts_with("pub")) == Some("mod")
            && head.contains('{');
        if !is_module {
            i += 1;
            continue;
        }
        // Blank from the attribute to the brace that closes the module. Braces are counted by line;
        // a lone brace in a string in the tests can only end the blanking early (the rest is read and
        // may fail the guard), or run it to the end of the file, as the old scan did.
        let mut depth = 0i32;
        let mut end = item;
        while end < lines.len() {
            depth += lines[end].matches('{').count() as i32;
            depth -= lines[end].matches('}').count() as i32;
            if depth <= 0 {
                break;
            }
            end += 1;
        }
        let last = end.min(lines.len() - 1);
        for line in &mut lines[start..=last] {
            *line = "";
        }
        i = end + 1;
    }
    lines
}

#[test]
fn no_code_path_deletes_the_users_model_files() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(
        files.len() > 50,
        "found the core's sources: {}",
        files.len()
    );
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        found.extend(removals_near_models(&file.display().to_string(), &text));
    }
    assert!(
        found.is_empty(),
        "a removal sits next to a model path (d162: never delete the user's models): {found:#?}"
    );
}

// vb-m11-L1: a #[cfg(test)] on a field or a fn in the middle of a file (learn_queue.rs, ipc/settings.rs)
// stopped the scan there, so every live removal below it went unseen. Only the tests module itself is
// left out now; the code before and after it, and around any other test-only item, is read.

#[test]
fn a_test_only_field_or_fn_mid_file_does_not_hide_the_live_code_below_it() {
    let text = "struct Queue {\n    #[cfg(test)]\n    attempts: usize,\n}\n\n#[cfg(test)]\nfn helper() {}\n\nfn drop_model(models_dir: &Path) {\n    std::fs::remove_dir_all(models_dir).ok();\n}\n";
    assert_eq!(
        removals_near_models("fixture.rs", text),
        vec!["fixture.rs:10 near [\"models_dir\"]".to_string()],
        "the live removal after the test-only field and fn is still caught"
    );
}

#[test]
fn a_tests_module_declared_in_another_file_does_not_hide_the_code_below_it() {
    let text = "#[cfg(test)]\nmod tests;\n\nfn drop_model(p: &Path) {\n    let model_path = p.join(\"a.gguf\");\n    std::fs::remove_file(model_path).ok();\n}\n";
    assert_eq!(
        removals_near_models("fixture.rs", text),
        vec!["fixture.rs:6 near [\"gguf\", \"model_path\"]".to_string()]
    );
}

#[test]
fn the_tests_module_is_left_out_and_code_after_it_is_read() {
    let text = "fn keep() {}\n\n#[cfg(test)]\n#[allow(unused)]\nmod tests {\n    fn t() {\n        let model_path = tmp();\n        std::fs::remove_file(model_path).ok();\n    }\n}\n\nfn later(models_dir: &Path) {\n    std::fs::remove_dir_all(models_dir).ok();\n}\n";
    assert_eq!(
        removals_near_models("fixture.rs", text),
        vec!["fixture.rs:13 near [\"models_dir\"]".to_string()],
        "the removal inside the tests module is not counted; the one after it is"
    );
}

#[test]
fn a_tests_module_on_its_attributes_line_is_left_out_too() {
    let text = "#[cfg(test)] mod tests {\n    fn t() { let model_path = tmp(); std::fs::remove_file(model_path).ok(); }\n}\n";
    assert_eq!(
        removals_near_models("fixture.rs", text),
        Vec::<String>::new()
    );
}
