//! Audio capture for dictation and meetings (phase 1 and 2). Handy's recorder is gone (t6
//! legacy-audio); `crate::audio_toolkit` keeps the output devices list.

pub mod aec;
pub mod loopback;
pub mod mic;

/// A block of captured audio: 16 kHz mono, `t_ms` on the meeting clock (docs/room/plans/t7.md).
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub t_ms: u64,
    pub pcm: Vec<f32>,
}
