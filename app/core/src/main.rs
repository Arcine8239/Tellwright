// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The trial copy has its own program (trial_main.rs). This one is what the installer bundles, so it
// can never be built as a trial.
#[cfg(feature = "trial")]
compile_error!(
    "the `trial` feature builds only `--bin whisper-core-trial`, never the installed app"
);

fn main() {
    whisper_core::launch()
}
