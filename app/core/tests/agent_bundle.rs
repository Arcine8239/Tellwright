//! The installer ships the agent sidecar (t6-22). `npm --prefix ai/agent run bundle` (the app's
//! beforeBuildCommand) writes app/ai/agent/dist; tauri.windows.conf.json bundles it as `agent` in the
//! install root, where `agent_dir` finds it next to the exe. These are the installer contents checks
//! for it (the integrator's check was manual; CoS ruling): the mapping and the staged files
//! (app-check runs `npm run bundle` before cargo test, as build.rs stages sherpa-libs), and an
//! installed copy on request (`WHISPER_INSTALL_DIR=<install folder> cargo test --test agent_bundle --
//! --ignored`).

use std::path::{Path, PathBuf};
use whisper_core::agent::sidecar::BUNDLED_ENTRY;

fn core() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn json(name: &str) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(core().join(name)).unwrap()).unwrap()
}

/// Every file an installed agent needs, relative to its folder.
fn agent_files() -> Vec<PathBuf> {
    [
        BUNDLED_ENTRY,
        "prompts/system.md",
        "NOTICES.md",
        "node_modules/@anthropic-ai/claude-agent-sdk-win32-x64/claude.exe",
        "node_modules/@anthropic-ai/claude-agent-sdk-win32-x64/package.json",
        "node_modules/@anthropic-ai/claude-agent-sdk-win32-x64/LICENSE.md",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn missing_in(dir: &Path) -> Vec<PathBuf> {
    agent_files()
        .into_iter()
        .filter(|f| !dir.join(f).is_file())
        .collect()
}

#[test]
fn the_installer_bundles_the_agent_beside_the_exe() {
    assert_eq!(
        json("tauri.windows.conf.json")["bundle"]["resources"]["../ai/agent/dist"],
        "agent",
        "tauri.windows.conf.json must bundle app/ai/agent/dist as <install>/agent"
    );
    let before = json("tauri.conf.json")["build"]["beforeBuildCommand"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        before.contains("npm --prefix ai/agent run bundle"),
        "the installer build must bundle the agent first: {before}"
    );
}

/// The sibling of speech_build.rs's release_bundle_contains_sherpa_dlls: the Windows bundle lists
/// the agent's folder, and every file the agent needs is staged there (main.mjs, prompts/, the
/// win32-x64 SDK package with claude.exe, the notices). Run `npm --prefix app/ai/agent run bundle`
/// first; app-check does.
#[cfg(windows)]
#[test]
fn release_bundle_contains_agent() {
    assert_eq!(
        json("tauri.windows.conf.json")["bundle"]["resources"]["../ai/agent/dist"],
        "agent",
        "tauri.windows.conf.json must list the agent's resources"
    );
    let dist = core().join("../ai/agent/dist");
    assert_eq!(
        missing_in(&dist),
        Vec::<PathBuf>::new(),
        "not staged in {} (run `npm --prefix app/ai/agent run bundle`)",
        dist.display()
    );
}

/// An installed copy has the agent beside its exe (the integrator's check of a real install).
#[test]
#[ignore = "needs WHISPER_INSTALL_DIR, an installed Whisper folder"]
fn an_installed_copy_has_the_agent() {
    let install = PathBuf::from(
        std::env::var_os("WHISPER_INSTALL_DIR")
            .expect("set WHISPER_INSTALL_DIR to the install folder"),
    );
    let agent = install.join("agent");
    assert_eq!(
        missing_in(&agent),
        Vec::<PathBuf>::new(),
        "in {}",
        agent.display()
    );
}
