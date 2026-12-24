//! The final pass on the running streamer (decision 78 h): one dictation's recording and its window
//! decodes, as the session's [`Pass`]. Shared by the app (`dictation::app`) and the dictation-replay
//! tool, so the replay runs exactly what the app runs.

use super::session::{Pass, Recording};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use whisper_ai::speech::final_pass::{FinalPass, PreDecoder, Span};
use whisper_ai::speech::Streamer;

/// The streamer, as the app and the replay hold it.
pub type SharedStreamer = Arc<Mutex<Option<Streamer>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Starts one dictation's pass: records the streamer from now on and begins a `PreDecoder`. None
/// without a loaded pass, or while speech is still loading (its early audio isn't on the
/// streamer's clock yet).
pub fn begin(
    final_pass: &Mutex<Option<FinalPass>>,
    streamer: &SharedStreamer,
) -> Option<Box<dyn Pass>> {
    let (pre, tells) = {
        let pass = lock(final_pass);
        let pass = pass.as_ref()?;
        (pass.begin(), pass.tells())
    };
    let audio = lock(streamer).as_mut()?.record();
    Some(Box::new(StreamerPass {
        pre,
        audio,
        streamer: streamer.clone(),
        tells,
    }))
}

/// A pass over a recording an earlier pass of the same take couldn't write down (Retry, live words
/// off): the final pass loaded now takes it whole.
pub fn again(
    final_pass: &Mutex<Option<FinalPass>>,
    streamer: &SharedStreamer,
    audio: Recording,
) -> Option<Box<dyn Pass>> {
    let pre = lock(final_pass).as_ref()?.begin_recorded();
    Some(Box::new(StreamerPass {
        pre,
        audio,
        streamer: streamer.clone(),
        tells: true,
    }))
}

/// One dictation's pass. Dropped when the dictation ends, is cancelled or fails, which stops its
/// recording (VB L2) and drops its queued decodes.
struct StreamerPass {
    pre: PreDecoder,
    audio: Recording,
    streamer: SharedStreamer,
    /// A failure is told to the user, not only logged (`FinalPass::tells`).
    tells: bool,
}

impl Pass for StreamerPass {
    fn on_final(&mut self, start_ms: u64, end_ms: u64) {
        let audio = lock(&self.audio);
        self.pre.on_final(Span { start_ms, end_ms }, &audio);
    }

    fn windowed(&self) -> bool {
        self.pre.windowed()
    }

    fn take_closed(&mut self) -> Vec<String> {
        self.pre.take_closed()
    }

    fn taken_until(&self) -> usize {
        self.pre.taken_until()
    }

    fn trailing_ms(&self) -> Vec<u64> {
        self.pre.trailing_at_finals().to_vec()
    }

    fn at_enter(&mut self) {
        let audio = lock(&self.audio);
        self.pre.at_enter(&audio);
    }

    fn window_ends(&self) -> Vec<usize> {
        self.pre.window_ends()
    }

    fn parts(&self, budget: Duration) -> Option<Vec<String>> {
        let parts = self.pre.parts(budget);
        if let Some(why) = self.pre.failed() {
            log::warn!("dictation: the final pass gave up: {why}");
        }
        parts
    }

    fn trouble(&self) -> Option<String> {
        (self.tells && !self.pre.heard_nothing()).then(|| {
            self.pre
                .failed()
                .unwrap_or_else(|| "it took too long".into())
        })
    }

    fn closer(&self) -> Option<Arc<AtomicBool>> {
        Some(self.pre.closer())
    }

    fn recording(&self) -> Option<Recording> {
        Some(self.audio.clone())
    }
}

impl Drop for StreamerPass {
    fn drop(&mut self) {
        if let Some(st) = lock(&self.streamer).as_mut() {
            st.stop_recording(&self.audio);
        }
    }
}
