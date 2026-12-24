//! Test helper for the capture desktop suite: plays a sine tone on the default output.
//! `tone --freq <hz> --seconds <s> [--child] [--pulse <ms>]`; with `--child` it starts a copy of
//! itself that plays, and waits for it, so a test can capture a parent whose child makes the sound.
//! `--pulse <ms>` plays `ms` of silence then `ms` of tone, repeated, so tests can line tracks up.
//! `--level <0-1>` is the tone's amplitude; the default is 0.01, about 1% of full scale (d154), so
//! a desktop suite run with nobody at the PC is barely audible. It never changes the PC's volume.

use rodio::source::{SineWave, Source};
use std::time::Duration;

fn arg(args: &[String], name: &str, default: f32) -> f32 {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(|v| v.parse().expect("a number"))
        .unwrap_or(default)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let freq = arg(&args, "--freq", 440.0);
    let seconds = arg(&args, "--seconds", 5.0);
    let pulse = arg(&args, "--pulse", 0.0);
    let level = arg(&args, "--level", 0.01);
    if args.iter().any(|a| a == "--child") {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--freq",
                &freq.to_string(),
                "--seconds",
                &seconds.to_string(),
                "--pulse",
                &pulse.to_string(),
                "--level",
                &level.to_string(),
            ])
            .status()
            .unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    // The device's own buffer size, as audio_feedback.rs: some Bluetooth outputs reject rodio's.
    let sink = rodio::DeviceSinkBuilder::from_default_device()
        .and_then(|b| {
            b.with_buffer_size(rodio::cpal::BufferSize::Default)
                .open_stream()
        })
        .expect("an output device");
    let player = rodio::Player::connect_new(sink.mixer());
    if pulse > 0.0 {
        let half = Duration::from_secs_f32(pulse / 1000.0);
        for _ in 0..(seconds * 1000.0 / (2.0 * pulse)) as u32 {
            player.append(
                SineWave::new(freq)
                    .take_duration(half)
                    .amplify(level)
                    .delay(half),
            );
        }
    } else {
        player.append(
            SineWave::new(freq)
                .take_duration(Duration::from_secs_f32(seconds))
                .amplify(level),
        );
    }
    player.sleep_until_end();
}
