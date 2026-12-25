//! The installer's third-party notices (VC-S-L2): `THIRD-PARTY-NOTICES.md` is bundled beside the exe
//! and carries every licence text the bundled libraries and assets need, in full.

use std::path::Path;

fn core() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn notices() -> String {
    std::fs::read_to_string(core().join("THIRD-PARTY-NOTICES.md")).unwrap()
}

#[test]
fn notices_are_bundled_beside_the_exe() {
    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(core().join("tauri.windows.conf.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        conf["bundle"]["resources"]["THIRD-PARTY-NOTICES.md"], "THIRD-PARTY-NOTICES.md",
        "tauri.windows.conf.json must bundle the notices to the install root"
    );
    let base: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(core().join("tauri.conf.json")).unwrap())
            .unwrap();
    let list = base["bundle"]["resources"].as_array().unwrap();
    assert!(list.iter().any(|r| r == "THIRD-PARTY-NOTICES.md"));
}

/// Decision 105: the final pass is on by default with Parakeet v2, so the model is in the default fetch
/// (group "chosen", like v3: on a fresh install the pass finds it) and NVIDIA is credited under CC-BY-4.0.
#[test]
fn parakeet_v2_is_fetched_by_default_and_credited() {
    let manifest = std::fs::read_to_string(core().join("../ai/models/manifest.toml"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        manifest.contains("name = \"parakeet-tdt-0.6b-v2-int8\"\ngroup = \"chosen\""),
        "the v2 entry must be in the default fetch"
    );
    let n = notices();
    for needle in [
        "NVIDIA Parakeet TDT 0.6B v2 and v3",
        "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2",
        "CC-BY-4.0",
        "https://creativecommons.org/licenses/by/4.0/",
        "quantized to int8",
    ] {
        assert!(n.contains(needle), "the Parakeet credit lacks {needle:?}");
    }
}

/// Apache-2.0 4(a) and MIT want the licence text itself to travel with each copy, not a link.
#[test]
fn every_bundled_component_has_its_full_licence_text() {
    let n = notices();
    for (what, needle) in [
        (
            "Apache-2.0, start",
            "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
        ),
        ("Apache-2.0, end", "END OF TERMS AND CONDITIONS"),
        ("ONNX Runtime", "Copyright (c) Microsoft Corporation"),
        ("Silero VAD", "Copyright (c) 2020-present Silero Team"),
        ("app shell", "Copyright (c) 2025 CJ Pais"),
        // Decision 78 (f): the project Whisper grew from, named on the licences page.
        (
            "Handy credit",
            "Built on Handy, an open-source dictation app by CJ Pais",
        ),
        ("OFL", "SIL OPEN FONT LICENSE Version 1.1"),
        ("Inter", "The Inter Project Authors"),
        ("Newsreader", "The Newsreader Project Authors"),
        ("Geist Mono", "The Geist Project Authors"),
        ("MIT body", "THE SOFTWARE IS PROVIDED \"AS IS\""),
    ] {
        assert!(n.contains(needle), "{what}: missing {needle:?}");
    }
}

/// The crate and npm package list (decision 78 g) is written before `tauri build` by the
/// beforeBuildCommand (whose failure stops the build), bundled beside the exe, and named by the app
/// notices. A plain cargo build has build.rs's stub, so the file is always there for tauri-build.
#[test]
fn the_dependency_list_is_generated_first_and_bundled_beside_the_exe() {
    let name = "THIRD-PARTY-DEPENDENCIES.md";
    let base: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(core().join("tauri.conf.json")).unwrap())
            .unwrap();
    let before = base["build"]["beforeBuildCommand"].as_str().unwrap();
    assert!(
        before.starts_with("node ../scripts/licences/third-party-deps.mjs && "),
        "generated first, and its failure stops the build: {before}"
    );
    assert!(base["bundle"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r == name));
    let win: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(core().join("tauri.windows.conf.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(win["bundle"]["resources"][name], name, "install root");
    assert!(
        core().join(name).is_file(),
        "build.rs writes a stub when it is missing"
    );
    assert!(notices().contains(name), "the app notices name the file");
}

/// ONNX Runtime's own third-party notices (decision 78 g) go beside the exe, unchanged: the 1.28.2
/// build's ThirdPartyNotices.txt (331,175 B; its SHA-256 is pinned in the repo-root THIRD-PARTY-NOTICES.md,
/// and `.gitattributes` keeps the bytes exact). The app notices name the file.
#[test]
fn onnxruntime_notices_are_bundled_beside_the_exe() {
    let name = "ONNXRUNTIME-THIRD-PARTY-NOTICES.txt";
    let win: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(core().join("tauri.windows.conf.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(win["bundle"]["resources"][name], name, "install root");
    let base: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(core().join("tauri.conf.json")).unwrap())
            .unwrap();
    let list = base["bundle"]["resources"].as_array().unwrap();
    assert!(list.iter().any(|r| r == name));
    let text = std::fs::read(core().join(name)).unwrap();
    assert_eq!(
        text.len(),
        331_175,
        "the file is the pinned one, byte for byte"
    );
    use sha2::{Digest, Sha256};
    let sha: String = Sha256::digest(&text)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        sha, "fb0af774b4d7cffc5b9d046f2aaeade2f37df2f80abf8033c95dfffcc77a8866",
        "the pinned SHA-256 (repo-root THIRD-PARTY-NOTICES.md)"
    );
    assert!(text.starts_with(b"THIRD PARTY SOFTWARE NOTICES AND INFORMATION"));
    assert!(notices().contains(name), "the app notices name the file");
}

/// The agent's own notices (t6-22) are named: agent\NOTICES.md is written by the bundle from what went
/// into it, and app/ai/agent/test/bundle.test.ts checks it. Node ships; Anthropic's SDK and its program do
/// not, and their terms are named for the person who fetches them.
#[test]
fn the_agent_notices_are_named() {
    let n = notices();
    for needle in [
        "agent\\NOTICES.md",
        "claude-agent-sdk-win32-x64",
        "are not in the installer",
        "agent\\node.exe",
        "llama\\libomp.dll",
        "llama\\LICENSE-LLVM-OpenMP",
        "\u{a9} Anthropic PBC. All rights reserved. Use is subject to the Legal Agreements",
        "https://code.claude.com/docs/en/legal-and-compliance",
    ] {
        assert!(n.contains(needle), "missing {needle:?}");
    }
}

/// Daylight replaced Mona Sans with Inter and Newsreader: a font that left the installer is not credited as shipped.
#[test]
fn the_replaced_font_is_not_credited() {
    assert!(!notices().contains("Mona Sans"));
}

/// Every pinned sherpa DLL the installer stages is named.
#[test]
fn every_shipped_dll_is_named() {
    let n = notices();
    let pins = std::fs::read_to_string(core().join("sherpa-dlls.toml")).unwrap();
    let names: Vec<&str> = pins
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('"'))
        .filter_map(|l| l.split_once('='))
        .map(|(name, _)| name.trim().trim_matches('"'))
        .collect();
    assert!(!names.is_empty());
    for name in &names {
        assert!(n.contains(name), "{name} isn't in the notices");
    }
}

/// The sound path's word list is SCOWL's: its Copyright file is
/// in the notices verbatim, the UKACD notice and the permission text included.
#[test]
fn the_scowl_word_list_is_credited_with_its_copyright() {
    let n = notices();
    for line in [
        "SCOWL 2020.12.07",
        "The collective work is Copyright 2000-2018 by Kevin Atkinson as well",
        "lists, the associated scripts, the output created from the scripts,",
        "Copyright (c) J Ross Beresford 1993-1999. All Rights Reserved.",
        "WordNet 1.6 Copyright 1997 by Princeton University.  All rights",
    ] {
        assert!(n.contains(line), "missing from the notices: {line}");
    }
}
