//! The window contract in tauri.conf.json: every window is declared once, hidden and not created at
//! startup, and has its own capability file. Code builds each from its declaration.

use serde_json::Value;

const WINDOWS: [(&str, &str); 5] = [
    ("main", "main.json"),
    ("overlay", "overlay.json"),
    ("notepad", "notepad.json"),
    ("hud", "hud.json"),
    ("agent-icon", "agent-icon.json"),
];

fn read_json(rel: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn every_window_is_declared_hidden_with_its_capability() {
    let conf = read_json("tauri.conf.json");
    let declared = conf["app"]["windows"].as_array().expect("app.windows");
    for (label, capability) in WINDOWS {
        let w = declared
            .iter()
            .find(|w| w["label"] == label)
            .unwrap_or_else(|| panic!("{label} is not declared in tauri.conf.json"));
        assert_eq!(w["visible"], false, "{label} must start hidden");
        assert_eq!(
            w["create"], false,
            "{label} must not be created before the app decides"
        );
        let cap = read_json(&format!("capabilities/{capability}"));
        let windows = cap["windows"].as_array().expect("windows");
        assert!(
            windows.iter().any(|w| w == label),
            "capabilities/{capability} does not name {label}"
        );
    }
    assert_eq!(declared.len(), WINDOWS.len(), "an undeclared extra window");
}
