//! Records a call for M2-SPIKE: the browser's process tree to `call.wav` and the echo-cancelled
//! mic to `mic.wav`, both 16 kHz mono 16-bit, on one meeting clock (both start at the same origin).
//! `record_call --pid <browser pid> --seconds <s> [--out <dir>]`

use clap::Parser;
use crossbeam_channel::{unbounded, Receiver};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use whisper_core::audio::aec::MicAec;
use whisper_core::audio::loopback::Loopback;
use whisper_core::audio::Frame;

#[derive(Parser)]
struct Args {
    /// The browser's top process (its whole process tree is captured).
    #[arg(long)]
    pid: u32,
    #[arg(long, default_value_t = 30)]
    seconds: u64,
    /// The folder for mic.wav and call.wav.
    #[arg(long, default_value = ".")]
    out: PathBuf,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    std::fs::create_dir_all(&args.out)?;
    let origin = Instant::now();
    let (call_tx, call_rx) = unbounded();
    let (mic_tx, mic_rx) = unbounded();
    let call = Loopback::process(args.pid, origin, call_tx)?;
    let (mic, aec) = MicAec::start(None, origin, mic_tx)?;
    eprintln!(
        "recording pid {} for {} s, echo cancellation {}",
        args.pid,
        args.seconds,
        if aec { "on" } else { "off (not offered)" }
    );
    // Each track streams to disk as it arrives; a writer ends when its capture is dropped.
    let call_path = args.out.join("call.wav");
    let mic_path = args.out.join("mic.wav");
    let call_writer = std::thread::spawn(move || write(&call_path, &call_rx));
    let mic_writer = std::thread::spawn(move || write(&mic_path, &mic_rx));
    std::thread::sleep(Duration::from_secs(args.seconds));
    drop(call);
    drop(mic);
    for writer in [call_writer, mic_writer] {
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("a wav writer panicked"))??;
    }
    Ok(())
}

/// Writes every frame from `rx` until its capture stops, each placed at its `t_ms`.
fn write(path: &Path, rx: &Receiver<Frame>) -> anyhow::Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec)?;
    let mut written = 0u64;
    for f in rx.iter() {
        // Frames are contiguous; pad only if one ever starts later than expected.
        while written < f.t_ms * 16 {
            w.write_sample(0i16)?;
            written += 1;
        }
        for s in f.pcm {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
            written += 1;
        }
    }
    w.finalize()?;
    eprintln!("{}: {:.1} s", path.display(), written as f32 / 16_000.0);
    Ok(())
}
