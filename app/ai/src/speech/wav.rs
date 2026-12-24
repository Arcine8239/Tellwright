//! Audio as a WAV file held in memory: what a transcription address takes. The audio is never
//! written to a new file on the way there.

use super::final_pass::RATE;

/// Bytes before the samples.
pub const HEADER: usize = 44;

/// `pcm` (16 kHz mono, -1 to 1) as a 16-bit WAV.
pub fn encode(pcm: &[f32]) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let rate = RATE as u32;
    let mut out = Vec::with_capacity(HEADER + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // one channel
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in pcm {
        // `as` saturates and turns NaN into 0.
        let v = (s * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_is_16_khz_mono_16_bit_with_the_samples_in_order() {
        let w = encode(&[0.0, 1.0, -1.0, 3.0, f32::NAN]);
        assert_eq!(w.len(), HEADER + 10);
        assert_eq!((&w[..4], &w[8..16]), (&b"RIFF"[..], &b"WAVEfmt "[..]));
        let u32_at = |i: usize| u32::from_le_bytes(w[i..i + 4].try_into().unwrap());
        assert_eq!(u32_at(4) as usize, w.len() - 8);
        assert_eq!((u32_at(24), u32_at(28), u32_at(40)), (16_000, 32_000, 10));
        let s: Vec<i16> = w[HEADER..]
            .chunks(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(
            s,
            [0, 32767, -32767, 32767, 0],
            "too loud is cut, not wrapped"
        );
    }
}
