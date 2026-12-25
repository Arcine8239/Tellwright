//! The app is shown as Tellwright, so no notice or error the core can send to a screen says the old
//! name. Every string in src/ is read: comments, tests and log macros aside, the old name is only
//! allowed in the strings listed below, each for its own reason.

use std::path::{Path, PathBuf};

const OLD: &str = "Whisper";

/// Another product's name (the other one, "hey whisper", is in lower case and never matches).
const OTHERS: &[&str] = &["Whisper Flow"];

/// (file under src, the whole string) where the old name stays.
const KEPT: &[(&str, &str)] = &[
    // The data folder keeps its name until the data moves.
    ("store/mod.rs", "Whisper"),
    (
        "tray_menu.rs",
        "Meetings found in this PC's Whisper folder. More…",
    ),
    // Names that saved data or other programs depend on, none of them shown.
    ("ai_config/keys.rs", "Whisper"),
    ("ai_config/keys.rs", "Whisper-trial"),
    // Test builds only (`cfg(any(test, feature = "desktop-tests"))`): this PC's own data and
    // models folders, so that a test run never resumes a download into them.
    ("ipc/download.rs", "Whisper"),
    ("ipc/download.rs", "Whisper-models"),
    ("input/insert.rs", "WhisperClipboard"),
    ("input/insert.rs", "WhisperClipboardOwner"),
    ("listener.rs", "Content-Type, X-Whisper-Token"),
    ("listener.rs", "X-Whisper-Token"),
    ("portable.rs", "Whisper Portable Mode"),
    // Only ever logged: detect.rs drops the first two and meeting/mod.rs logs them; settings.rs
    // hands the third to warn!.
    ("meeting/proc.rs", "the window belongs to Whisper"),
    ("meeting/proc.rs", "the window in front is Whisper's"),
    (
        "settings.rs",
        "settings: the settings file was damaged; copying it to {} failed ({:?}); the damaged \
         file is not saved over, and changes stay unsaved until Whisper restarts",
    ),
];

const LOGS: &[&str] = &[
    "trace!",
    "debug!",
    "info!",
    "warn!",
    "error!",
    "println!",
    "eprintln!",
];

/// `source` with comments and string and char literals blanked, and each string literal's start and
/// text (a `\` line break joined, as the compiler joins it).
fn split(source: &str) -> (Vec<u8>, Vec<(usize, String)>) {
    let s = source.as_bytes();
    let mut code = s.to_vec();
    let mut strings = Vec::new();
    let word = |b: u8| b == b'_' || b.is_ascii_alphanumeric();
    let mut i = 0;
    while i < s.len() {
        let start = i;
        let rest = &s[i..];
        if rest.starts_with(b"//") {
            while i < s.len() && s[i] != b'\n' {
                i += 1;
            }
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            while i < s.len() {
                if s[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if s[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if (rest.starts_with(b"r\"") || rest.starts_with(b"r#"))
            && (i == 0 || !word(s[i - 1]) || s[i - 1] == b'b')
            && rest[1..].iter().find(|&&b| b != b'#') == Some(&b'"')
        {
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            let open = i + 2 + hashes;
            let end = format!("\"{}", "#".repeat(hashes));
            let close = open + source[open..].find(&end).expect("a raw string ends");
            strings.push((start, source[open..close].to_string()));
            i = close + end.len();
        } else if s[i] == b'"' {
            i += 1;
            while s[i] != b'"' {
                i += if s[i] == b'\\' { 2 } else { 1 };
            }
            let mut lines = source[start + 1..i].split("\\\n");
            let mut text = lines.next().unwrap_or_default().to_string();
            lines.for_each(|l| text.push_str(l.trim_start()));
            strings.push((start, text));
            i += 1;
        } else if s[i] == b'\'' && rest.get(1) == Some(&b'\\') {
            i += 3;
            while s[i] != b'\'' {
                i += 1;
            }
            i += 1;
        } else if s[i] == b'\''
            && source[i + 1..]
                .chars()
                .next()
                .is_some_and(|c| s.get(i + 1 + c.len_utf8()) == Some(&b'\''))
        {
            i += 2 + source[i + 1..].chars().next().map_or(1, char::len_utf8);
        } else {
            // Anything else, a lifetime's quote included.
            i += 1;
            continue;
        }
        for b in &mut code[start..i] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    (code, strings)
}

/// The end of the bracket opened at `open`.
fn closing(code: &[u8], open: usize) -> usize {
    let (up, down) = (code[open], if code[open] == b'{' { b'}' } else { b']' });
    let mut depth = 0;
    for (i, &b) in code.iter().enumerate().skip(open) {
        if b == up {
            depth += 1;
        } else if b == down {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    code.len()
}

/// The spans of the items built only for tests.
fn test_items(code: &[u8]) -> Vec<(usize, usize)> {
    let marks: [&[u8]; 4] = [
        b"#[cfg(test)]",
        b"#[cfg(all(test",
        b"#[test]",
        b"#[tokio::test",
    ];
    let mut spans = Vec::new();
    for start in 0..code.len() {
        if !marks.iter().any(|m| code[start..].starts_with(m)) {
            continue;
        }
        let mut depth = 0;
        let mut i = closing(code, start + 1) + 1;
        while i < code.len() {
            match code[i] {
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                b'{' if depth == 0 => {
                    spans.push((start, closing(code, i)));
                    break;
                }
                // A field, a `use` or a statement: it ends here.
                b';' | b',' | b'}' if depth == 0 => {
                    spans.push((start, i));
                    break;
                }
                _ => {}
            }
            i += 1;
        }
    }
    spans
}

/// Whether the string at `at` is inside a log macro's brackets.
fn logged(code: &[u8], at: usize) -> bool {
    let mut depth = 0;
    for i in (0..at).rev() {
        match code[i] {
            b')' => depth += 1,
            b'(' if depth > 0 => depth -= 1,
            b'(' => {
                let before = String::from_utf8_lossy(&code[i.saturating_sub(16)..i]);
                if LOGS.iter().any(|m| before.trim_end().ends_with(m)) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// The strings in `source` that could reach a screen and say the old name.
fn shown_old_name(source: &str) -> Vec<(usize, String)> {
    let (code, strings) = split(source);
    let tests = test_items(&code);
    strings
        .into_iter()
        .filter(|(_, text)| {
            OTHERS
                .iter()
                .fold(text.clone(), |t, other| t.replace(other, ""))
                .contains(OLD)
        })
        .filter(|(at, _)| !tests.iter().any(|(a, b)| (*a..=*b).contains(at)))
        .filter(|(at, _)| !logged(&code, *at))
        .map(|(at, text)| (source[..at].matches('\n').count() + 1, text))
        .collect()
}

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
fn nothing_the_core_can_show_says_the_old_name() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(files.len() > 20, "no sources read");
    let mut found = Vec::new();
    let mut kept = vec![false; KEPT.len()];
    for f in &files {
        let name = f.strip_prefix(&src).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        let text = std::fs::read_to_string(f).unwrap().replace("\r\n", "\n");
        for (line, string) in shown_old_name(&text) {
            match KEPT.iter().position(|k| *k == (&*name, &*string)) {
                Some(at) => kept[at] = true,
                None => found.push(format!("{name}:{line}: {string:?}")),
            }
        }
    }
    assert!(
        found.is_empty(),
        "these can be shown and say {OLD}:\n{}",
        found.join("\n")
    );
    let unused: Vec<_> = KEPT.iter().zip(&kept).filter(|(_, used)| !**used).collect();
    assert!(
        unused.is_empty(),
        "kept but no longer there, so take them off the list: {unused:?}"
    );
}

/// The reading itself: it must see a shown string and pass over the rest.
#[test]
fn the_reading_finds_only_what_can_be_shown() {
    let source = r##"
        // "Whisper in a comment" /* and "Whisper here" */
        const QUOTE: char = '"';
        fn a<'a>(x: &'a str) {
            log::warn!("Whisper logged {}", name("Whisper in a log call"));
            let _ = format!("restart \
                             Whisper {x}");
        }
        struct S {
            #[cfg(test)]
            hook: u8,
        }
        fn b() -> &'static str {
            r#"Open "Whisper""#
        }
        const FLOW: &str = "Whisper Flow stays";
        #[cfg(test)]
        mod tests {
            fn t() {
                assert_eq!(x, "Whisper in a test");
            }
        }
    "##;
    let found: Vec<String> = shown_old_name(source).into_iter().map(|f| f.1).collect();
    assert_eq!(found, ["restart Whisper {x}", "Open \"Whisper\""]);
}
