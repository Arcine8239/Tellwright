//! Meeting notes: per-segment transcription, speaker naming, remembered voices and summaries.
//! Stubs from interface pack 2 (docs/room/plans/t7.md "Shared interfaces"); t7 Tasks 5 and 6 fill them.

pub mod asr;
pub mod diarize;
pub mod names;
pub mod summary;
pub mod voices;

pub use voices::VoiceStore;

/// The meeting page a reader event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Meet,
    Zoom,
}

/// What the browser extension saw on the page. Mirrors core's `ReaderKind`
/// (`app/core/src/ipc/meeting.rs`) variant for variant and field for field, except core's
/// `#[serde(other)] Unknown`, which core drops instead of converting (a newer extension's kinds mean
/// nothing to naming). `tests/names.rs::reader_kind_mirrors_core` matches it exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderKind {
    Participants {
        names: Vec<String>,
    },
    Speaking {
        name: String,
    },
    Caption {
        name: String,
        text: String,
    },
    /// The extension's heartbeat (every 15 s and on change). While a tab's readers are `Lost`, that
    /// tab's page events aren't trusted; other tabs are unaffected. An `Ok` never ends a speaking span.
    Status {
        readers: Readers,
        reason: String,
    },
}

/// Whether the extension can still read the meeting page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readers {
    Ok,
    Lost,
}

/// The core's `ReaderEvent`, mirrored here because this crate never depends on the core; the core
/// converts, moving `t_ms` from Unix milliseconds onto the meeting clock that segments use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderEventAi {
    pub t_ms: u64,
    pub platform: Platform,
    pub kind: ReaderKind,
    /// The browser tab the event came from (one tab is one call), as core's `ReaderEvent::tab`.
    /// "Readers lost" is scoped per tab. `None` (no tab sent) counts as one tab of its own.
    pub tab: Option<i64>,
}
