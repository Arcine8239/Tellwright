//! The trial copy's program, `whisper-core-trial.exe` (`--features trial`; see trial.rs). Its own
//! name, so nobody mistakes it for the installed app's.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    whisper_core::launch()
}
