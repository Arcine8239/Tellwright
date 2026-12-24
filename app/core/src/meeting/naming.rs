//! What speaker naming (`whisper_ai::meeting::names::assign`) needs from a meeting's audio, for t7
//! Task 8: each diarization cluster's mean voice, and whether a mic segment is the call bleeding
//! into the mic.

use std::collections::BTreeMap;
use whisper_ai::meeting::diarize::Turn;
use whisper_ai::meeting::names::BLEED_ENERGY_RATIO;

/// Samples per millisecond at the meeting's sample rate (VB C-5).
const PER_MS: u64 = super::session::SAMPLE_RATE as u64 / 1_000;

/// Turns shorter than this make a poor voice sample, so they don't count toward a cluster's voice.
pub const MIN_TURN_MS: u64 = 2_000;

/// Each cluster's voice: the embeddings of its turns of at least `MIN_TURN_MS`, averaged, then
/// L2-normalised (VC on diarize 8bf1590). A cluster with no long-enough turn, or whose embeddings
/// all fail, is left out. Sorted by cluster.
pub fn cluster_means(
    pcm: &[f32],
    turns: &[Turn],
    embed: impl Fn(&[f32]) -> anyhow::Result<Vec<f32>>,
) -> Vec<(u32, Vec<f32>)> {
    let mut sums: BTreeMap<u32, (Vec<f32>, usize)> = BTreeMap::new();
    for t in turns {
        if t.end_ms.saturating_sub(t.start_ms) < MIN_TURN_MS {
            continue;
        }
        // The audio there really is, not just the turn's times: a turn past the end of the audio
        // would embed a sliver (VB C-3).
        let Some(audio) = span(pcm, t.start_ms, t.end_ms) else {
            continue;
        };
        if (audio.len() as u64) < MIN_TURN_MS * PER_MS {
            continue;
        }
        let emb = match embed(audio) {
            // A non-finite embedding is skipped and said, not averaged into the cluster (VB C-4).
            Ok(emb) if !emb.is_empty() && emb.iter().all(|v| v.is_finite()) => emb,
            Ok(emb) => {
                if !emb.is_empty() {
                    log::warn!(
                        "meeting: a voice sample of cluster {} wasn't finite",
                        t.cluster
                    );
                }
                continue;
            }
            Err(e) => {
                log::warn!(
                    "meeting: a voice sample of cluster {} wasn't embedded: {e:#}",
                    t.cluster
                );
                continue;
            }
        };
        let (sum, n) = sums
            .entry(t.cluster)
            .or_insert_with(|| (vec![0.0; emb.len()], 0));
        if sum.len() != emb.len() {
            log::warn!("meeting: cluster {} embeddings differ in size", t.cluster);
            continue;
        }
        for (s, e) in sum.iter_mut().zip(&emb) {
            *s += e;
        }
        *n += 1;
    }
    sums.into_iter()
        .filter(|(_, (_, n))| *n > 0)
        .filter_map(|(cluster, (sum, n))| {
            let mean: Vec<f32> = sum.iter().map(|s| s / n as f32).collect();
            let norm = mean.iter().map(|v| v * v).sum::<f32>().sqrt();
            if norm > 0.0 && norm.is_finite() {
                Some((cluster, mean.iter().map(|v| v / norm).collect()))
            } else {
                log::warn!("meeting: cluster {cluster} has no usable voice; it's left out");
                None
            }
        })
        .collect()
}

/// Whether the mic segment over `start_ms..end_ms` is the call bleeding into the mic: the call
/// track's energy over it is at least `BLEED_ENERGY_RATIO` times the mic's (call ≥ 3× mic; VC on
/// diarize 8bf1590). A silent mic under a live call counts as bleed; silence on both doesn't.
pub fn is_bleed(mic: &[f32], call: &[f32], start_ms: u64, end_ms: u64) -> bool {
    let energy = |pcm: &[f32]| {
        span(pcm, start_ms, end_ms)
            .map(|s| s.iter().map(|v| v * v).sum::<f32>())
            .unwrap_or(0.0)
    };
    let (mic, call) = (energy(mic), energy(call));
    call > 0.0 && call >= BLEED_ENERGY_RATIO * mic
}

/// The samples of `start_ms..end_ms`, cut to the audio there is; `None` if none.
fn span(pcm: &[f32], start_ms: u64, end_ms: u64) -> Option<&[f32]> {
    let len = pcm.len() as u64;
    let start = start_ms.saturating_mul(PER_MS).min(len) as usize;
    let end = end_ms.saturating_mul(PER_MS).min(len) as usize;
    (end > start).then(|| &pcm[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(start_ms: u64, end_ms: u64, cluster: u32) -> Turn {
        Turn {
            start_ms,
            end_ms,
            cluster,
        }
    }

    /// Fake embedder: the sample's mean level and its length, so each turn's input is visible.
    fn fake(pcm: &[f32]) -> anyhow::Result<Vec<f32>> {
        let mean = pcm.iter().sum::<f32>() / pcm.len() as f32;
        Ok(vec![mean, 1.0])
    }

    /// VC (diarize 8bf1590): turns of at least 2 s, embedded, averaged per cluster, L2-normalised.
    #[test]
    fn a_clusters_voice_is_its_long_turns_averaged_and_normalised() {
        // 0-3 s at 0.2 (cluster 1), 3-4 s at 0.9 (cluster 1, too short), 4-7 s at 0.6 (cluster 1),
        // 7-10 s at 0.5 (cluster 2).
        let mut pcm = vec![0.2; 48_000];
        pcm.extend(vec![0.9; 16_000]);
        pcm.extend(vec![0.6; 48_000]);
        pcm.extend(vec![0.5; 48_000]);
        let turns = [
            turn(0, 3_000, 1),
            turn(3_000, 4_000, 1),
            turn(4_000, 7_000, 1),
            turn(7_000, 10_000, 2),
        ];
        let means = cluster_means(&pcm, &turns, fake);
        assert_eq!(means.iter().map(|(c, _)| *c).collect::<Vec<_>>(), [1, 2]);
        let unit = |a: f32, b: f32| {
            let n = (a * a + b * b).sqrt();
            [a / n, b / n]
        };
        let close = |got: &[f32], want: [f32; 2]| {
            got.len() == 2 && (got[0] - want[0]).abs() < 1e-4 && (got[1] - want[1]).abs() < 1e-4
        };
        assert!(close(&means[0].1, unit(0.4, 1.0)), "{:?}", means[0].1);
        assert!(close(&means[1].1, unit(0.5, 1.0)), "{:?}", means[1].1);
    }

    #[test]
    fn a_cluster_with_only_short_or_failed_turns_is_left_out() {
        let pcm = vec![0.3; 16_000 * 10];
        let turns = [
            turn(0, 1_500, 1),
            turn(2_000, 5_000, 2),
            turn(5_000, 9_000, 3),
        ];
        let embed = |pcm: &[f32]| {
            if pcm.len() > 16_000 * 3 {
                anyhow::bail!("model busy")
            }
            fake(pcm)
        };
        let means = cluster_means(&pcm, &turns, embed);
        assert_eq!(means.iter().map(|(c, _)| *c).collect::<Vec<_>>(), [2]);
        assert!(
            cluster_means(&pcm, &[turn(20_000, 30_000, 4)], fake).is_empty(),
            "past the audio"
        );
    }

    /// VC (diarize 8bf1590): bleed is the call at least BLEED_ENERGY_RATIO times the mic, in that
    /// direction.
    #[test]
    fn bleed_is_the_call_loud_against_the_mic() {
        let mic = vec![0.1f32; 16_000];
        let call = |times: f32| vec![0.1 * times.sqrt(); 16_000];
        let ratio = BLEED_ENERGY_RATIO;
        assert!(is_bleed(&mic, &call(ratio * 1.05), 0, 1_000));
        assert!(!is_bleed(&mic, &call(ratio * 0.95), 0, 1_000));
        assert!(
            is_bleed(&[0.0; 16_000], &call(1.0), 0, 1_000),
            "a silent mic under the call"
        );
        assert!(
            !is_bleed(&[0.0; 16_000], &[0.0; 16_000], 0, 1_000),
            "silence on both"
        );
    }

    /// VB C-3: a turn whose times are long enough but whose audio runs out is too short to count.
    #[test]
    fn a_turn_past_the_end_of_the_audio_is_measured_by_its_audio() {
        let pcm = vec![0.3; 16_000 * 5];
        let means = cluster_means(&pcm, &[turn(4_500, 9_000, 1), turn(0, 3_000, 2)], fake);
        assert_eq!(means.iter().map(|(c, _)| *c).collect::<Vec<_>>(), [2]);
        assert!(!is_bleed(&pcm, &pcm, u64::MAX - 5, u64::MAX), "no overflow");
    }

    /// VB C-4: a non-finite embedding is skipped; the cluster keeps its good turns.
    #[test]
    fn a_non_finite_embedding_is_skipped_not_the_cluster() {
        let pcm = vec![0.3; 16_000 * 6];
        // The first turn (0-3 s) embeds to NaN; the second (3-6 s) is fine.
        let calls = std::cell::Cell::new(0);
        let embed = |pcm: &[f32]| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                return Ok(vec![f32::NAN, 1.0]);
            }
            fake(pcm)
        };
        let means = cluster_means(&pcm, &[turn(0, 3_000, 1), turn(3_000, 6_000, 1)], embed);
        assert_eq!(means.len(), 1);
        assert!(means[0].1.iter().all(|v| v.is_finite()));
    }
}
