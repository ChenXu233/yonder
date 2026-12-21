//! Voice cues are rendered by the same library on every frontend.
pub(crate) use farwing_audio::voice::sounds::{play, play_recording};
pub(crate) use farwing_client_core::features::voice::settings::Sound;
#[cfg(feature = "desktop")]
pub(crate) use farwing_client_core::features::voice::settings::SoundGroup;
