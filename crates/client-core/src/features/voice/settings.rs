//! Voice settings, device choices and notification policy for a local profile.
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const FILE: &str = "voice-settings.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noise {
    Off,
    #[default]
    Standard,
    Ai,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// A call for this account.
    Ring,
    /// This device calls.
    Ringback,
    Joined,
    Left,
    /// Someone came into this device's channel.
    Came,
    Went,
    Muted,
    Unmuted,
    Message,
    /// Someone in this device's channel started or ended a share.
    LiveStarted,
    LiveEnded,
    /// Moved to another channel or disconnected by a moderator.
    Removed,
}

/// The switches of the voice settings, one per kind of sound.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SoundGroup {
    Calls,
    /// This device joining and leaving.
    Presence,
    /// Others joining and leaving.
    People,
    Mute,
    Messages,
    Live,
    Removed,
}

impl SoundGroup {
    pub const ALL: [SoundGroup; 7] = [
        Self::Calls,
        Self::Presence,
        Self::People,
        Self::Mute,
        Self::Messages,
        Self::Live,
        Self::Removed,
    ];
}

impl Sound {
    pub fn group(self) -> SoundGroup {
        match self {
            Self::Ring | Self::Ringback => SoundGroup::Calls,
            Self::Joined | Self::Left => SoundGroup::Presence,
            Self::Came | Self::Went => SoundGroup::People,
            Self::Muted | Self::Unmuted => SoundGroup::Mute,
            Self::Message => SoundGroup::Messages,
            Self::LiveStarted | Self::LiveEnded => SoundGroup::Live,
            Self::Removed => SoundGroup::Removed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Sends while the level is over the threshold.
    #[default]
    Activity,
    /// Sends while the key is held.
    PushToTalk,
}

/// A shortcut code interpreted by the frontend. The field name preserves
/// existing profiles, which store Windows virtual-key codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub vk: u16,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    /// Endpoint IDs; `None`: the system's default.
    pub input: Option<String>,
    pub output: Option<String>,
    /// The camera for voice channels (its ID); `None`: the first one.
    pub camera: Option<String>,
    pub echo: bool,
    pub noise: Noise,
    /// Automatic gain.
    pub gain: bool,
    /// Microphone volume (percent, 0–200), before anything else.
    pub input_volume: u8,
    pub mode: Mode,
    /// Activity threshold (dBFS); `None`: follows the background noise.
    pub threshold_db: Option<f32>,
    pub key: Option<Key>,
    /// Keys that toggle mute and deafen, wherever the focus is.
    pub mute_key: Option<Key>,
    pub deafen_key: Option<Key>,
    /// Output volume (percent, 0–200).
    pub volume: u8,
    /// Each person's volume (percent), by account.
    pub volumes: BTreeMap<String, u8>,
    /// Each account's share sound (percent), apart from its voice.
    pub share_volumes: BTreeMap<String, u8>,
    /// People this device does not play, by account.
    pub muted: BTreeSet<String>,
    /// Sounds' volume (percent of the output volume).
    pub sound_volume: u8,
    /// Kinds of sounds turned off.
    pub sounds_off: BTreeSet<SoundGroup>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            camera: None,
            echo: true,
            noise: Noise::Standard,
            gain: true,
            input_volume: 100,
            mode: Mode::Activity,
            threshold_db: None,
            key: None,
            mute_key: None,
            deafen_key: None,
            volume: 100,
            volumes: BTreeMap::new(),
            share_volumes: BTreeMap::new(),
            muted: BTreeSet::new(),
            sound_volume: 60,
            sounds_off: BTreeSet::new(),
        }
    }
}

impl VoiceSettings {
    /// Existing partial files use the original per-field defaults.
    pub fn load(directory: &Path) -> Self {
        crate::storage::read(&directory.join(FILE))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        crate::storage::write(&directory.join(FILE), self)
    }

    /// What `user` is played at (0–2).
    pub fn gain_of(&self, user: &str) -> f32 {
        if self.muted.contains(user) {
            0.0
        } else {
            f32::from(*self.volumes.get(user).unwrap_or(&100)) / 100.0
        }
    }

    /// How loud `user`'s share sound plays (0–2).
    pub fn share_gain_of(&self, user: &str) -> f32 {
        f32::from(*self.share_volumes.get(user).unwrap_or(&100)) / 100.0
    }

    /// `sound`'s volume (0–2), `None` when it is off.
    pub fn sound_level(&self, sound: Sound) -> Option<f32> {
        let level = f32::from(self.sound_volume) / 100.0 * f32::from(self.volume) / 100.0;
        (!self.sounds_off.contains(&sound.group()) && level > 0.0).then_some(level)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_voice_profiles_keep_device_ids_keys_and_independent_gains() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("farwing-voice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir)?;
        assert_eq!(VoiceSettings::load(&dir), VoiceSettings::default());
        let path = dir.join("voice-settings.json");
        std::fs::write(
            &path,
            br#"{
            "mode":"push_to_talk","key":{"vk":5},"input":"mic-0","output":"out-1",
            "volume":80,"noise":"ai","muted":["bob"],"volumes":{"bob":120},
            "share_volumes":{"bob":50},"sounds_off":["calls"]
        }"#,
        )?;
        let mut settings = VoiceSettings::load(&dir);
        assert_eq!(settings.mode, Mode::PushToTalk);
        assert_eq!(settings.key, Some(Key { vk: 5 }));
        assert_eq!(settings.input.as_deref(), Some("mic-0"));
        assert_eq!(settings.output.as_deref(), Some("out-1"));
        assert_eq!(settings.noise, Noise::Ai);
        assert_eq!(settings.input_volume, 100);
        assert_eq!(settings.gain_of("bob"), 0.0);
        assert_eq!(settings.share_gain_of("bob"), 0.5);
        assert!(settings.sound_level(Sound::Ringback).is_none());
        assert!((settings.sound_level(Sound::Message).unwrap() - 0.48).abs() < 0.0001);

        settings.muted.clear();
        settings.save(&dir)?;
        let restored = VoiceSettings::load(&dir);
        assert_eq!(restored, settings);
        assert_eq!(restored.gain_of("bob"), 1.2);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
