//! The app never sends a key just to show its own window. tao's `set_focus` taps left Alt with
//! SendInput when Windows refuses the foreground (tao c3bee28, `force_window_active`), and that tap
//! lands in whatever the person is working in. The same tap follows a window built fullscreen.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let p = entry.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_window_is_brought_forward_with_a_key() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&root.join("src"), &mut files);
    assert!(files.len() > 20, "no sources read");
    let mut found = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            // Off Windows the crate's focus call sends nothing, so it may stay there.
            let elsewhere = lines[i.saturating_sub(2)..i]
                .iter()
                .any(|l| l.contains("cfg(not(windows))"));
            if (line.contains(".set_focus()") && !elsewhere)
                || line.contains("set_fullscreen(")
                || line.contains(".fullscreen(true)")
            {
                found.push(format!("{}:{}: {}", f.display(), i + 1, line.trim()));
            }
        }
    }
    for conf in ["tauri.conf.json", "tauri.windows.conf.json"] {
        let text = std::fs::read_to_string(root.join(conf)).unwrap_or_default();
        if text.replace(' ', "").contains("\"fullscreen\":true") {
            found.push(format!("{conf}: a window built fullscreen"));
        }
    }
    assert!(
        found.is_empty(),
        "these can send Alt:\n{}",
        found.join("\n")
    );
}
