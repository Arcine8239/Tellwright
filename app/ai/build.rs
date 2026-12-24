fn main() {
    // sherpa-onnx's DLLs are loaded from the models folder at run time (`models::load_sherpa`), not at
    // start-up: Windows 11 ships an older onnxruntime.dll in System32, which the normal DLL search
    // finds before PATH and which crashes sherpa-onnx (it needs ORT API 28; System32's is 1.17).
    // Only sherpa-onnx-c-api.dll is imported by our binaries (it imports onnxruntime.dll itself, which
    // load_sherpa has already loaded by full path). LNK4199 is the linker noting a binary that uses
    // no sherpa call at all. whisper-core's build.rs needs the same lines.
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if windows && std::env::var_os("CARGO_FEATURE_SHERPA").is_some() {
        println!("cargo:rustc-link-arg=/DELAYLOAD:sherpa-onnx-c-api.dll");
        println!("cargo:rustc-link-arg=/IGNORE:4199");
        println!("cargo:rustc-link-lib=delayimp");
    }
}
