fn main() {
    check_speech_libs();
    stage_sherpa_dlls();
    ensure_agent_bundle_dir();
    ensure_dependency_list();
    generate_tray_translations();

    // CPAL (handy-recorder's and rodio's) links two CoreAudio functions that
    // only exist on macOS 14.2+. Weak-link the framework so Whisper still
    // launches on older macOS (minimumSystemVersion is 10.15).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,CoreAudio");
    }

    // Every linked target (the app and its test binaries) gets the Common Controls v6 manifest.
    // tauri-build adds it to the app only, and a test binary without it fails to load with
    // STATUS_ENTRYPOINT_NOT_FOUND (comctl32 v5 lacks TaskDialogIndirect).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("windows-app-manifest.xml");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());

        // sherpa-onnx's C API DLL loads at run time, not at start-up
        // (`whisper_ai::models::load_sherpa`, called before any sherpa use, loads it by full path,
        // beside the exe or from the models folder, so its own onnxruntime import resolves there): Windows 11 ships an older
        // onnxruntime.dll in System32, which the normal DLL search finds first and which crashes
        // sherpa-onnx (it needs ORT API 28; System32's is 1.17). whisper-core imports nothing from
        // onnxruntime itself, so only the C API DLL is delay-loaded. Harmless (a linker note)
        // while nothing imports it.
        println!("cargo:rustc-link-arg=/DELAYLOAD:sherpa-onnx-c-api.dll");
        println!("cargo:rustc-link-lib=delayimp");
    }
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
    )
    .expect("tauri-build failed")
}

/// Where fetch-models.ps1 puts sherpa-onnx's libraries.
const SPEECH_LIB_HINT: &str =
    r"<models folder>\sherpa-onnx-lib-v2.0.3\sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-lib\lib";

/// The `speech` feature links sherpa-onnx's pinned libraries from SHERPA_ONNX_LIB_DIR. Fails the
/// build early with what to do when they aren't there (.cargo/config.toml's placeholder, or a folder
/// fetch-models.ps1 hasn't filled), rather than deep in sherpa-onnx-sys. Covers every build: cargo,
/// app-check and the installer's `tauri build`.
fn check_speech_libs() {
    println!("cargo:rerun-if-env-changed=SHERPA_ONNX_LIB_DIR");
    if std::env::var_os("CARGO_FEATURE_SPEECH").is_none() {
        return;
    }
    let dir = std::env::var("SHERPA_ONNX_LIB_DIR").unwrap_or_default();
    let lib = std::path::Path::new(&dir).join("sherpa-onnx-c-api.lib");
    if !lib.is_file() {
        panic!(
            "whisper-core's `speech` feature (on by default) needs sherpa-onnx v2.0.3's libraries, \
             but SHERPA_ONNX_LIB_DIR ({dir:?}) has no sherpa-onnx-c-api.lib. Run \
             app/ai/scripts/fetch-models.ps1, then set SHERPA_ONNX_LIB_DIR to {SPEECH_LIB_HINT} \
             (scripts/app-check.ps1 does), or build with --no-default-features for no speech engine."
        );
    }
}

fn ensure_agent_bundle_dir() {
    // tauri.windows.conf.json bundles app/ai/agent/dist (written by `npm --prefix ai/agent run bundle`,
    // the beforeBuildCommand) to <install>/agent (t6-22). tauri-build fails on a missing resource
    // folder, so a plain `cargo build` gets it empty; a built bundle in it is kept as it is.
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest_dir.join("../ai/agent/dist");
    std::fs::create_dir_all(&dist).expect("create app/ai/agent/dist");
}

/// tauri.windows.conf.json bundles THIRD-PARTY-DEPENDENCIES.md (decision 78 g), which the
/// beforeBuildCommand writes with scripts/licences/third-party-deps.mjs before `tauri build`, and
/// whose failure stops that build. tauri-build fails on a missing resource, so a plain `cargo build`
/// gets a stub saying so; a generated list is kept as it is.
fn ensure_dependency_list() {
    const STUB: &str = "Not generated in this build.";
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let list = manifest_dir.join("THIRD-PARTY-DEPENDENCIES.md");
    println!("cargo:rerun-if-changed={}", list.display());
    let generated = std::fs::read_to_string(&list).is_ok_and(|t| !t.contains(STUB));
    // A release build is what `tauri build` bundles: it must carry the generated list, never the
    // stub (VB L4), which the beforeBuildCommand guarantees unless it was skipped.
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        assert!(
            generated,
            "a release build needs the generated THIRD-PARTY-DEPENDENCIES.md, not the stub: run \
             `npm run licences` first (tauri build's beforeBuildCommand does, after `npm --prefix app/ui ci`)"
        );
        return;
    }
    if !list.is_file() {
        std::fs::write(
            &list,
            format!(
                "# Third-party dependencies\n\n{STUB} The release build writes this file with \
                 `npm run licences` (scripts/licences/third-party-deps.mjs) before `tauri build`.\n"
            ),
        )
        .expect("write the THIRD-PARTY-DEPENDENCIES.md stub");
    }
}

/// Empties the sherpa-libs staging folder. When it can't (a running app holds a DLL there) it says
/// so: a stale DLL left behind would be bundled, never checked against the pins (t6-vf-170).
fn clear_staging(dest: &std::path::Path) {
    if let Err(e) = std::fs::remove_dir_all(dest) {
        if e.kind() != std::io::ErrorKind::NotFound {
            println!("cargo:warning=sherpa-libs could not be cleared ({e}); a stale DLL there would ship");
        }
    }
}

/// Ships the speech engine with the app (`speech` feature, Windows; planner #40): each DLL pinned in
/// sherpa-dlls.toml is read from SHERPA_ONNX_LIB_DIR, checked against its SHA-256 (a mismatch fails
/// the build), and written to `sherpa-libs/` (bundled to the install root by tauri.windows.conf.json)
/// and next to the dev exe in the target folder. `whisper_ai::models::load_sherpa` loads the copies
/// beside the exe when they are there. The app imports sherpa-onnx-c-api.dll delay-loaded (above), so
/// it still starts when they are missing; only speech then fails.
fn stage_sherpa_dlls() {
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if !windows {
        return;
    }
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    if std::env::var_os("CARGO_FEATURE_SPEECH").is_none() {
        // No speech engine (`--no-default-features`): sherpa-libs/ is still there, empty, since
        // tauri.windows.conf.json bundles it (a missing folder fails tauri-build, VC
        // vc-t6-speech-L1), and emptied so no DLL from a speech build ships without the engine.
        let dest = manifest_dir.join("sherpa-libs");
        clear_staging(&dest);
        std::fs::create_dir_all(&dest).expect("create sherpa-libs staging dir");
        return;
    }
    let pins_path = manifest_dir.join("sherpa-dlls.toml");
    println!("cargo:rerun-if-changed={}", pins_path.display());
    let pins = std::fs::read_to_string(&pins_path).expect("read sherpa-dlls.toml");
    let src = PathBuf::from(std::env::var("SHERPA_ONNX_LIB_DIR").unwrap_or_default());
    let dest = manifest_dir.join("sherpa-libs");
    clear_staging(&dest);
    std::fs::create_dir_all(&dest).expect("create sherpa-libs staging dir");
    // OUT_DIR is <target>/<profile>/build/<package>/out: the dev exe lives in <target>/<profile>.
    let profile_dir = std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .and_then(|out| out.ancestors().nth(3).map(PathBuf::from));
    let mut staged = 0;
    for (name, want) in sherpa_pins(&pins) {
        let from = src.join(&name);
        println!("cargo:rerun-if-changed={}", from.display());
        let bytes = std::fs::read(&from)
            .unwrap_or_else(|e| panic!("sherpa-onnx DLL {}: {e}", from.display()));
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got != want {
            panic!(
                "{} does not match its pin in sherpa-dlls.toml (got {got}, want {want}): refetch it with app/ai/scripts/fetch-models.ps1",
                from.display()
            );
        }
        std::fs::write(dest.join(&name), &bytes).expect("stage a sherpa-onnx DLL");
        if let Some(dir) = &profile_dir {
            // Best effort: a running dev app may hold the old copy open.
            let _ = std::fs::write(dir.join(&name), &bytes);
        }
        staged += 1;
    }
    assert!(staged > 0, "sherpa-dlls.toml pins no DLL");
    println!("cargo:warning=Staged {staged} pinned sherpa-onnx DLL(s)");
}

/// The `"name" = "sha256"` lines of sherpa-dlls.toml.
fn sherpa_pins(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(str::trim)
        .filter(|l| l.starts_with('"'))
        .filter_map(|l| {
            let (name, sha) = l.split_once('=')?;
            let name = name.trim().trim_matches('"');
            let sha = sha.trim().trim_matches('"');
            (name.ends_with(".dll") && sha.len() == 64).then(|| (name.to_string(), sha.to_string()))
        })
        .collect()
}

/// Generate tray menu translations from frontend locale files.
///
/// Source of truth: app/ui/src/i18n/locales/*/translation.json
/// The English "tray" section defines the struct fields, plus every
/// `errors.*Title` for notice titles.
fn generate_tray_translations() {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    let out_dir = std::env::var("OUT_DIR").unwrap();
    let locales_dir = Path::new("../ui/src/i18n/locales");

    println!("cargo:rerun-if-changed=../ui/src/i18n/locales");

    // Collect all locale translations
    let mut translations: BTreeMap<String, serde_json::Value> = BTreeMap::new();

    for entry in fs::read_dir(locales_dir).unwrap().flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let lang = path.file_name().unwrap().to_str().unwrap().to_string();
        let json_path = path.join("translation.json");

        println!("cargo:rerun-if-changed={}", json_path.display());

        let content = fs::read_to_string(&json_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();

        // The tray's own menu labels are literals in tray_menu.rs (design pass O2); what the tray
        // takes from the locales is the notice titles.
        let titles: serde_json::Map<String, serde_json::Value> = parsed
            .get("errors")
            .and_then(|errors| errors.as_object())
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.ends_with("Title"))
            .map(|(key, title)| (key.clone(), title.clone()))
            .collect();
        if !titles.is_empty() {
            translations.insert(lang, serde_json::Value::Object(titles));
        }
    }

    // English defines the schema
    let english = translations.get("en").unwrap().as_object().unwrap();
    let fields: Vec<_> = english
        .keys()
        .map(|k| (camel_to_snake(k), k.clone()))
        .collect();

    // Generate code
    let mut out = String::from(
        "// Auto-generated from src/i18n/locales/*/translation.json - do not edit\n\n",
    );

    // Struct
    out.push_str("#[derive(Debug, Clone)]\npub struct TrayStrings {\n");
    for (rust_field, _) in &fields {
        out.push_str(&format!("    pub {rust_field}: String,\n"));
    }
    out.push_str("}\n\n");

    // Static map
    out.push_str(
        "pub static TRANSLATIONS: Lazy<HashMap<&'static str, TrayStrings>> = Lazy::new(|| {\n",
    );
    out.push_str("    let mut m = HashMap::new();\n");

    for (lang, tray) in &translations {
        out.push_str(&format!("    m.insert(\"{lang}\", TrayStrings {{\n"));
        for (rust_field, json_key) in &fields {
            let val = tray.get(json_key).and_then(|v| v.as_str()).unwrap_or("");
            out.push_str(&format!(
                "        {rust_field}: \"{}\".to_string(),\n",
                escape_string(val)
            ));
        }
        out.push_str("    });\n");
    }

    out.push_str("    m\n});\n");

    fs::write(Path::new(&out_dir).join("tray_translations.rs"), out).unwrap();

    println!(
        "cargo:warning=Generated tray translations: {} languages, {} fields",
        translations.len(),
        fields.len()
    );
}

fn camel_to_snake(s: &str) -> String {
    s.chars()
        .enumerate()
        .fold(String::new(), |mut acc, (i, c)| {
            if c.is_uppercase() && i > 0 {
                acc.push('_');
            }
            acc.push(c.to_lowercase().next().unwrap());
            acc
        })
}

fn escape_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
