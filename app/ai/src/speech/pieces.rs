//! Where recorded audio may be cut before it goes to a transcription address: at silences, found
//! from the audio's own loudness, so no speech model has to be loaded for it. It leans to "speech":
//! a quiet word sent for nothing costs little, one left out is lost.

use super::final_pass::RATE;

/// Samples in one loudness frame (20 ms).
const FRAME: usize = (RATE / 50) as usize;
/// The background is measured over this many frames (30 s) at a time, so a room that gets louder
/// halfway is measured again.
const BLOCK: usize = 1_500;
/// Speech is this much louder than the background (about 9.5 dB)...
const OVER_FLOOR: f32 = 3.0;
/// ...but never asked to be louder than the second or allowed to be quieter than the first.
const MIN_LEVEL: f32 = 0.002;
const MAX_LEVEL: f32 = 0.02;
/// A sound shorter than this many loud frames (100 ms) is a click.
const MIN_LOUD: usize = 5;
/// Audio kept on both sides of speech.
const PAD: usize = (RATE / 5) as usize;

/// A stretch of audio, in samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
}

impl Range {
    pub fn len(&self) -> usize {
        self.end - self.start
    }
    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }
    pub fn start_ms(&self) -> u64 {
        ms(self.start)
    }
    pub fn end_ms(&self) -> u64 {
        ms(self.end)
    }
}

/// Milliseconds in `samples`.
pub fn ms(samples: usize) -> u64 {
    samples as u64 * 1000 / RATE
}

/// Samples in `ms` milliseconds.
pub fn samples(ms: u64) -> usize {
    (ms * RATE / 1000) as usize
}

fn level(pcm: &[f32]) -> f32 {
    (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len().max(1) as f32).sqrt()
}

/// The stretches with sound in them, in order, each with a little audio kept around it. Quiet
/// shorter than `silence_ms` doesn't end a stretch.
pub fn speech(pcm: &[f32], silence_ms: u64) -> Vec<Range> {
    let levels: Vec<f32> = pcm.chunks(FRAME).map(level).collect();
    let mut loud = Vec::with_capacity(levels.len());
    for block in levels.chunks(BLOCK) {
        let mut sorted = block.to_vec();
        sorted.sort_by(f32::total_cmp);
        let floor = sorted[sorted.len() / 10];
        let need = (floor * OVER_FLOOR).clamp(MIN_LEVEL, MAX_LEVEL);
        loud.extend(block.iter().map(|l| *l > need));
    }
    let gap = samples(silence_ms) / FRAME;
    // First loud frame, one past the last, and how many were loud.
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    for i in (0..loud.len()).filter(|&i| loud[i]) {
        match found.last_mut() {
            Some((_, end, n)) if i - *end < gap => {
                *end = i + 1;
                *n += 1;
            }
            _ => found.push((i, i + 1, 1)),
        }
    }
    let mut out: Vec<Range> = Vec::new();
    for (a, b, _) in found.into_iter().filter(|f| f.2 >= MIN_LOUD) {
        let before = out.last().map_or(0, |r| r.end);
        out.push(Range {
            start: (a * FRAME).saturating_sub(PAD).max(before),
            end: (b * FRAME + PAD).min(pcm.len()),
        });
    }
    out
}

/// `r` in back-to-back pieces of at most `max` samples, each cut at the quietest 20 ms of the last
/// `search` samples before the limit (a breath, not mid-word).
pub fn split(pcm: &[f32], r: Range, max: usize, search: usize) -> Vec<Range> {
    let max = max.max(2 * FRAME);
    let (mut out, mut start) = (Vec::new(), r.start);
    while r.end - start > max {
        let limit = start + max;
        let from = limit - search.min(max / 2).max(FRAME);
        let mut best = (f32::INFINITY, limit);
        let mut at = from;
        while at + FRAME <= limit {
            let l = level(&pcm[at..at + FRAME]);
            // A tie goes to the later cut, so pieces stay long.
            if l <= best.0 {
                best = (l, at + FRAME / 2);
            }
            at += FRAME / 2;
        }
        out.push(Range { start, end: best.1 });
        start = best.1;
    }
    out.push(Range { start, end: r.end });
    out
}

/// `speech` gathered into stretches of at most `max` samples, each running from its first sound to
/// its last. Silence longer than `max_gap` is left out. Sound that is itself longer than `max` is cut
/// by `split`.
pub fn chunks(pcm: &[f32], speech: &[Range], max: usize, max_gap: usize) -> Vec<Range> {
    let mut out: Vec<Range> = Vec::new();
    for r in speech.iter().filter(|r| !r.is_empty()) {
        for piece in split(pcm, *r, max, samples(5_000)) {
            match out.last_mut() {
                Some(c)
                    if piece.end - c.start <= max
                        && piece.start.saturating_sub(c.end) <= max_gap =>
                {
                    c.end = piece.end
                }
                _ => out.push(piece),
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn tone(ms: u64) -> Vec<f32> {
        noise_at(ms, 0.3)
    }

    /// A 440 Hz tone at `peak`.
    fn noise_at(ms: u64, peak: f32) -> Vec<f32> {
        (0..samples(ms))
            .map(|n| peak * (2.0 * std::f32::consts::PI * 440.0 * n as f32 / RATE as f32).sin())
            .collect()
    }

    pub(crate) fn quiet(ms: u64) -> Vec<f32> {
        vec![0.0; samples(ms)]
    }

    fn near(got: u64, want: u64) {
        assert!(got.abs_diff(want) <= 40, "{got} ms, want about {want} ms");
    }

    #[test]
    fn sound_is_found_with_a_little_kept_around_it() {
        let pcm = [
            quiet(1000),
            tone(1000),
            quiet(300),
            tone(500),
            quiet(2000),
            tone(800),
        ]
        .concat();
        let s = speech(&pcm, 600);
        assert_eq!(s.len(), 2, "300 ms of quiet doesn't end a stretch: {s:?}");
        near(s[0].start_ms(), 800);
        near(s[0].end_ms(), 3000);
        near(s[1].start_ms(), 4600);
        assert_eq!(s[1].end, pcm.len(), "never past the audio");
    }

    #[test]
    fn a_steady_background_is_not_speech_but_quiet_talk_over_it_is() {
        let pcm = [
            noise_at(5000, 0.004),
            noise_at(1000, 0.03),
            noise_at(5000, 0.004),
        ]
        .concat();
        let s = speech(&pcm, 600);
        assert_eq!(s.len(), 1, "{s:?}");
        near(s[0].start_ms(), 4800);
        assert!(speech(&quiet(3000), 600).is_empty());
        assert!(speech(&[], 600).is_empty());
        let click = [quiet(500), tone(40), quiet(500)].concat();
        assert!(speech(&click, 600).is_empty());
        assert_eq!(
            speech(&tone(70_000), 600).len(),
            1,
            "talk with no pause is still talk"
        );
    }

    #[test]
    fn a_long_talk_is_cut_at_a_breath_and_nothing_is_lost() {
        let pcm = [tone(8000), quiet(100), tone(9000)].concat();
        let whole = Range {
            start: 0,
            end: pcm.len(),
        };
        let cut = split(&pcm, whole, samples(10_000), samples(5_000));
        assert_eq!(cut.len(), 2);
        near(cut[0].end_ms(), 8050);
        assert_eq!(
            (cut[0].start, cut[1].start, cut[1].end),
            (0, cut[0].end, pcm.len())
        );
        let even = split(
            &tone(35_000),
            Range {
                start: 0,
                end: samples(35_000),
            },
            samples(10_000),
            samples(5_000),
        );
        assert!(even
            .iter()
            .all(|r| !r.is_empty() && r.len() <= samples(10_000)));
        assert!(even.windows(2).all(|w| w[0].end == w[1].start));
        assert_eq!(even.last().unwrap().end, samples(35_000));
    }

    #[test]
    fn chunks_stay_within_the_limit_and_leave_long_silence_out() {
        let r = |a: u64, b: u64| Range {
            start: samples(a),
            end: samples(b),
        };
        let pcm = quiet(120_000);
        let s = [
            r(0, 4_000),
            r(5_000, 9_000),
            r(9_500, 12_000),
            r(60_000, 61_000),
        ];
        assert_eq!(
            chunks(&pcm, &s, samples(10_000), samples(10_000)),
            [r(0, 9_000), r(9_500, 12_000), r(60_000, 61_000)]
        );
    }
}
