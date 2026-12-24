use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug, Clone, Default)]
#[command(name = "whisper", about = "Tellwright - Speech to Text")]
pub struct CliArgs {
    /// Start with the main window hidden
    #[arg(long)]
    pub start_hidden: bool,

    /// Disable the system tray icon
    #[arg(long)]
    pub no_tray: bool,

    /// Toggle transcription on/off (sent to the running instance, or starts
    /// recording once Whisper has launched)
    #[arg(long)]
    pub toggle_transcription: bool,

    /// The same as --toggle-transcription: every dictation gets Whisper's AI
    /// edit now, so there is no separate post-processing (kept for old scripts)
    #[arg(long)]
    pub toggle_post_process: bool,

    /// Cancel the current operation (sent to the running instance; does
    /// nothing if Whisper isn't running yet)
    #[arg(long)]
    pub cancel: bool,

    /// Enable debug mode with verbose logging
    #[arg(long)]
    pub debug: bool,

    /// Adds a pending-words file (t10-5) to the word list as suggestions the user keeps or drops,
    /// then exits. Nothing goes live without the user's Keep; running it again adds nothing.
    /// Hidden: run once by hand on an install. Exit code 0 means imported, 1 means rejected (nothing
    /// written); a release build shows its one-line report only when stdout and stderr are
    /// redirected (`> out.txt 2>&1`), since the app has no console.
    #[arg(long, value_name = "FILE", hide = true)]
    pub import_words_pending: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// d149: the old speech engine's headless transcription went with the engine, so its flags
    /// are no longer accepted.
    #[test]
    fn the_old_engines_flags_are_gone() {
        for flags in [
            &["whisper", "--transcribe-file", "a.wav"][..],
            &["whisper", "-f", "a.wav"],
            &["whisper", "--model", "small"],
            &["whisper", "--device-index", "0"],
            &["whisper", "--list-devices"],
            &["whisper", "--list-models"],
            &["whisper", "--repeat", "2"],
            &["whisper", "--json"],
        ] {
            assert!(
                CliArgs::try_parse_from(flags).is_err(),
                "{flags:?} is still accepted"
            );
        }
    }

    #[test]
    fn the_kept_flags_still_parse() {
        let args = CliArgs::try_parse_from([
            "whisper",
            "--start-hidden",
            "--no-tray",
            "--toggle-transcription",
            "--cancel",
            "--debug",
            "--import-words-pending",
            "words.json",
        ])
        .unwrap();
        assert!(args.start_hidden && args.no_tray && args.toggle_transcription);
        assert!(args.cancel && args.debug);
        assert_eq!(args.import_words_pending, Some(PathBuf::from("words.json")));
    }
}
