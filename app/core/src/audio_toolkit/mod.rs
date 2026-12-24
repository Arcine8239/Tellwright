//! What is left of Handy's audio toolkit: the output devices feedback sounds play through, and the
//! CPAL host they use. The batch path's decoding, VAD, chunking and text clean-up went with the old
//! speech engine (d149).
pub mod audio;
pub mod utils;

pub use audio::list_output_devices;
pub use utils::get_cpal_host;
