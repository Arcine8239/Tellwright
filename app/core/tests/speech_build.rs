//! The default build has the speech engine compiled in (whisper-core's `speech` feature): without it
//! `Streamer::start` bails with "no speech engine" and neither dictation nor meeting ASR can run.
//! Nothing is loaded: the models folder doesn't exist, so the start fails before any library load.

#[test]
fn default_build_has_the_speech_engine() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("no-models-here");
    let err = match whisper_ai::speech::Streamer::start(&missing) {
        Ok(_) => panic!("a streamer started from a folder with no models"),
        Err(e) => format!("{e:#}"),
    };
    assert!(
        !err.contains("no speech engine"),
        "built without the speech engine: {err}"
    );
}

/// The installer ships the pinned sherpa-onnx DLLs beside the exe (planner #40): the Windows bundle
/// maps build.rs's `sherpa-libs/` to the install root, and every DLL staged there matches its
/// SHA-256 in sherpa-dlls.toml (copied from the manifest entry's hash-checked archive).
#[cfg(windows)]
#[test]
fn release_bundle_contains_sherpa_dlls() {
    use sha2::{Digest, Sha256};
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));

    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(core.join("tauri.windows.conf.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        conf["bundle"]["resources"]["sherpa-libs"], ".",
        "tauri.windows.conf.json must bundle sherpa-libs/ to the install root"
    );

    let pins = std::fs::read_to_string(core.join("sherpa-dlls.toml")).unwrap();
    let pins: Vec<(&str, &str)> = pins
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('"'))
        .filter_map(|l| l.split_once('='))
        .map(|(n, s)| (n.trim().trim_matches('"'), s.trim().trim_matches('"')))
        .collect();
    let names: Vec<&str> = pins.iter().map(|(n, _)| *n).collect();
    for needed in ["onnxruntime.dll", "sherpa-onnx-c-api.dll"] {
        assert!(names.contains(&needed), "{needed} is not pinned");
    }
    for (name, want) in pins {
        let staged = core.join("sherpa-libs").join(name);
        let bytes = std::fs::read(&staged)
            .unwrap_or_else(|e| panic!("{} is not staged: {e}", staged.display()));
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(got, want, "{name} does not match its pin");
    }
}

/// t6-vf-170: build.rs empties `sherpa-libs/` before it stages the pinned DLLs. When it can't (a
/// running app holds a DLL there) it says so; dropping the error ships a stale DLL the pins never checked.
#[test]
fn build_rs_says_when_it_cannot_clear_the_staging_folder() {
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(core.join("build.rs")).unwrap();
    assert!(
        !src.contains("let _ = std::fs::remove_dir_all"),
        "build.rs throws away a remove_dir_all error"
    );
    assert!(
        src.contains("cargo:warning=sherpa-libs"),
        "build.rs gives no warning when sherpa-libs/ cannot be cleared"
    );
}
