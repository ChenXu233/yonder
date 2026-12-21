//! Locate this profile's voice settings.
use anyhow::{Context, Result};
pub(crate) use farwing_client_core::features::voice::settings::VoiceSettings;
#[cfg(feature = "desktop")]
pub(crate) use farwing_client_core::features::voice::settings::{Key, Mode};

pub(crate) fn load() -> VoiceSettings {
    crate::product::local_data_dir()
        .map(|dir| VoiceSettings::load(&dir))
        .unwrap_or_default()
}

pub(crate) fn save(settings: &VoiceSettings) -> Result<()> {
    settings.save(&crate::product::local_data_dir().context("LOCALAPPDATA unavailable")?)
}
