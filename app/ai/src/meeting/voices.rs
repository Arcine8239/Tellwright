//! Remembered voices. The trait is the interface: the core's `Db` implements it (t7 Task 3), and
//! t7 Task 5 part 2 (M2-ASR) uses it.

/// Named speaker embeddings that survive across meetings.
pub trait VoiceStore: Send + Sync {
    fn voices(&self) -> anyhow::Result<Vec<(String, Vec<f32>)>>;
    fn remember(&self, name: &str, emb: &[f32]) -> anyhow::Result<()>;
}
