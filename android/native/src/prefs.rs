//! What the controller remembers between launches: the session it signed in
//! with, and the transport every device starts at.
//!
//! The transport is the protocol's own [`StreamSettings`] — the exact type
//! `session.start` carries — so the saved file, the settings page and the
//! offer cannot drift apart.

use anyhow::{Context, Result};
use farwing_protocol::session::{Quality, StreamSettings, WeakNetwork};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The custom-bitrate ceiling, as the desktop's viewer allows (Mbps).
pub const MAX_CUSTOM_MBPS: u32 = 500;

/// A signed-in session, kept so a relaunch does not ask for the password
/// again. The token is bound to this device by the server; it is held by
/// Android Keystore when available, and only falls back to the app's private
/// files when the Keystore cannot be opened.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSession {
    pub server: String,
    pub username: String,
    /// Empty while the token lives in Keystore.
    pub token: String,
    /// The token is in Android Keystore under [`TOKEN_ENTRY`].
    pub keyring: bool,
}

impl SavedSession {
    /// The token to send, reading the Keystore when the file keeps none.
    pub fn token(&self) -> Result<String> {
        if !self.keyring {
            return Ok(self.token.clone());
        }
        load_token()?.context("Android Keystore has no session token")
    }
}

/// The Keystore entry the login token is filed under.
const TOKEN_ENTRY: &str = "session-token";

#[cfg(target_os = "android")]
fn token_entry() -> Result<keyring::Entry> {
    keyring::Entry::new(env!("ANDROID_PACKAGE"), TOKEN_ENTRY).context("open Android Keystore entry")
}

#[cfg(target_os = "android")]
fn store_token(token: &str) -> Result<()> {
    token_entry()?
        .set_password(token)
        .context("store session token in Android Keystore")
}

#[cfg(target_os = "android")]
fn load_token() -> Result<Option<String>> {
    match token_entry()?.get_password() {
        Ok(token) => Ok(Some(token)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("read session token from Android Keystore"),
    }
}

#[cfg(target_os = "android")]
fn forget_token() -> Result<()> {
    match token_entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error).context("remove session token from Android Keystore"),
    }
}

#[cfg(not(target_os = "android"))]
fn store_token(_token: &str) -> Result<()> {
    anyhow::bail!("Android Keystore unavailable")
}

#[cfg(not(target_os = "android"))]
fn forget_token() -> Result<()> {
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn load_token() -> Result<Option<String>> {
    Ok(None)
}

/// Everything the app restores on launch.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub session: Option<SavedSession>,
    /// What a session starts at until a device says otherwise.
    pub stream: StreamSettings,
    /// Per-device overrides: a phone on cellular wants a different tier than
    /// the same phone on Wi-Fi.
    pub devices: BTreeMap<String, StreamSettings>,
    /// How a finger drives the host's pointer: the trackpad mode leaves the
    /// pointer where it was and moves it by the finger's delta. Remembered
    /// across sessions, because it is a habit, not a per-device setting.
    pub trackpad: bool,
    /// Smart two-finger recognition (pinch local zoom vs parallel scroll);
    /// false keeps legacy two-finger drag = wheel and instant two-finger tap.
    pub smart_gestures: bool,
    /// Two-finger tap opens the remote right-click menu (after a short window
    /// that lets a two-finger double tap zoom instead).
    pub two_finger_right: bool,
    /// Light phone haptics on pinch lock and drag arming.
    pub gesture_haptics: bool,    /// How the phone's keyboard gets text across: true types straight into
    /// the remote caret, false collects a string in a field and sends it
    /// whole. Also a habit, so it is kept the same way.
    pub direct_typing: bool,
    /// Playback volume in percent (0..=200, 100 = unity gain).
    pub audio_volume: u8,
    pub audio_muted: bool,
    /// Automatic clipboard synchronisation (text and images).
    pub clipboard_sync: bool,
    /// Synchronise clipboard file lists where the host permits files.
    pub clipboard_files: bool,
    /// Offer the software H.264 4:4:4 decoder so the lossless / true-colour
    /// picture can be requested. Off by default: software decoding costs CPU.
    pub lossless444: bool,
    /// Offer 10-bit HEVC decoders where MediaCodec reports Main10 support.
    pub ten_bit: bool,
    /// Prefer browsing public shared-storage directories directly when
    /// MANAGE_EXTERNAL_STORAGE has been granted by the user.
    pub storage_all: bool,
    /// Built-in picture tools (the Android replacement for native plugins).
    pub sharpen: bool,
    pub color_filter: u8,
    pub crosshair: bool,
    pub grid: bool,
    pub pip: bool,
}

/// The transport a phone starts at: automatic quality, the link decides the
/// tier and re-decides as its estimate moves; frames give way before pixels,
/// which reads better on a small screen than a stutter.
pub fn default_stream() -> StreamSettings {
    StreamSettings {
        quality: Quality::Auto,
        bitrate_kbps: 0,
        fps: 60,
        // None: the host picks the best codec both sides decode (H.264, H.265
        // or AV1 — whatever this phone's MediaCodec advertised).
        codec: None,
        cursor: true,
        weak_network: WeakNetwork::FrameRate,
        ..Default::default()
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            session: None,
            stream: default_stream(),
            devices: BTreeMap::new(),
            trackpad: false,
            smart_gestures: true,
            two_finger_right: true,
            gesture_haptics: true,
            direct_typing: true,
            audio_volume: 100,
            audio_muted: false,
            clipboard_sync: true,
            clipboard_files: true,
            lossless444: false,
            ten_bit: true,
            storage_all: false,
            sharpen: false,
            color_filter: 0,
            crosshair: false,
            grid: false,
            pip: false,
        }
    }
}

impl Preferences {
    /// The transport this device starts at.
    pub fn stream_for(&self, device_id: &str) -> StreamSettings {
        self.devices.get(device_id).copied().unwrap_or(self.stream)
    }

    /// Remember a change for `device_id`, and return what the session should
    /// now ask for.
    pub fn set_stream_for(&mut self, device_id: &str, stream: StreamSettings) -> StreamSettings {
        let stream = self.clean_stream(stream);
        if stream == self.stream {
            self.devices.remove(device_id);
        } else {
            self.devices.insert(device_id.to_owned(), stream);
        }
        stream
    }

    /// Forget the login but keep the transport choices.
    pub fn sign_out(&mut self) {
        self.clear_token();
        self.session = None;
    }

    pub fn signed_in(&self) -> Option<&SavedSession> {
        self.session
            .as_ref()
            .filter(|session| !session.server.is_empty())
    }

    /// Record a successful sign-in. `keyring` says whether Keystore took the
    /// token, in which case the file keeps none.
    /// Keep only what this device is allowed to offer: 4:4:4 and the lossless
    /// tier are gated by the user's software-decoder switch, and lossless uses
    /// full chroma.
    pub fn clean_stream(&self, stream: StreamSettings) -> StreamSettings {
        let mut stream = sane(stream);
        if !self.lossless444 {
            stream.chroma444 = false;
            if stream.quality == Quality::Lossless {
                stream.quality = Quality::Ultra;
                stream.bitrate_kbps = 0;
            }
        } else if stream.quality == Quality::Lossless {
            stream.chroma444 = true;
        }
        stream
    }

    pub fn signed_in_with(&mut self, server: &str, username: &str, token: &str) -> SavedSession {
        let keyring = store_token(token).is_ok();
        if !keyring {
            log::warn!(
                "Android Keystore unavailable; keeping the session token in private app files"
            );
        }
        let session = SavedSession {
            server: server.to_owned(),
            username: username.to_owned(),
            token: if keyring {
                String::new()
            } else {
                token.to_owned()
            },
            keyring,
        };
        self.session = Some(session.clone());
        session
    }

    /// Drop the token everywhere: the file, and the Keystore entry the file
    /// pointed at. A revoked token left in the Keystore is still a live secret
    /// on the device, so signing out removes it rather than orphaning it.
    pub fn clear_token(&mut self) {
        if let Err(error) = forget_token() {
            log::warn!("could not clear the Android Keystore token: {error:#}");
        }
        if let Some(session) = &mut self.session {
            session.token.clear();
            session.keyring = false;
        }
    }
}

/// The frame rate the settings page calls 自动: the protocol's maximum. The host
/// clamps it to the refresh rate of the display it encodes, which is what
/// "follow the screen" means; the host's own menu resolves 自动 the same way,
/// because it has no value for it either.
pub const FOLLOW_SCREEN_FPS: u32 = 240;

/// The smallest custom bitrate the host takes, kbit/s.
const MIN_CUSTOM_KBPS: u32 = 1_000;

/// Keep a setting the host can act on: the frame rate is 0 ("自动") or inside
/// the range the host takes, and a custom bitrate is inside the range it
/// accepts — a smaller one is refused on the wire, so it is never stored.
pub fn sane(stream: StreamSettings) -> StreamSettings {
    let mut stream = stream;
    stream.fps = match stream.fps {
        0 => 0,
        fps => fps.min(FOLLOW_SCREEN_FPS),
    };
    if stream.quality == Quality::Custom {
        stream.bitrate_kbps = stream
            .bitrate_kbps
            .clamp(MIN_CUSTOM_KBPS, MAX_CUSTOM_MBPS * 1_000);
    } else {
        stream.bitrate_kbps = 0;
    }
    stream
}

/// The file the preferences live in.
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join("preferences.json"),
        }
    }

    /// The saved preferences, or the defaults. A file this build cannot read
    /// is reported and replaced on the next save instead of blocking startup.
    pub fn load(&self) -> Preferences {
        let Ok(bytes) = std::fs::read(&self.path) else {
            return Preferences::default();
        };
        match serde_json::from_slice(&bytes) {
            Ok(preferences) => preferences,
            Err(error) => {
                log::warn!("saved Android preferences are unreadable: {error}");
                Preferences::default()
            }
        }
    }

    pub fn save(&self, preferences: &Preferences) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).context("create Android preferences directory")?;
        }
        let bytes = serde_json::to_vec_pretty(preferences).context("encode Android preferences")?;
        // Written beside the file and renamed: a save that dies half way must
        // not leave a truncated file that the next launch reads as "signed out".
        let staging = self.path.with_extension("json.new");
        std::fs::write(&staging, bytes).context("write Android preferences")?;
        std::fs::rename(&staging, &self.path).context("replace Android preferences")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_protocol::session::Codec;

    fn in_memory() -> (Store, tempdir::Dir) {
        let dir = tempdir::Dir::new();
        (Store::new(dir.path()), dir)
    }

    /// A default that is already what a phone wants: no custom bitrate, the
    /// link decides the tier.
    #[test]
    fn the_default_transport_is_automatic_and_frame_rate_first() {
        let stream = default_stream();
        assert_eq!(stream.quality, Quality::Auto);
        assert_eq!(stream.bitrate_kbps, 0);
        assert_eq!(stream.weak_network, WeakNetwork::FrameRate);
        assert_eq!(stream.codec, None);
        assert!(stream.cursor);
    }

    /// Signing in again after a relaunch is the point of the file: it comes
    /// back with the same server and account.
    #[test]
    fn the_session_survives_a_round_trip() {
        let (store, _dir) = in_memory();
        let mut preferences = Preferences::default();
        preferences.signed_in_with("https://yonder.example.com:8443", "alice", "token-1");
        store.save(&preferences).expect("save");

        let loaded = store.load();
        let session = loaded.signed_in().expect("a saved session");
        assert_eq!(session.server, "https://yonder.example.com:8443");
        assert_eq!(session.username, "alice");
        // Without Keystore (the host build) the token stays in the file.
        assert_eq!(session.token().expect("token"), "token-1");
    }

    /// A device with its own tier does not change the default, and going back
    /// to the default drops the override instead of pinning a copy.
    #[test]
    fn a_device_override_is_a_difference_not_a_copy() {
        let mut preferences = Preferences::default();
        let mut stream = default_stream();
        stream.quality = Quality::Low;
        assert_eq!(preferences.set_stream_for("phone", stream), stream);
        assert_eq!(preferences.stream_for("phone").quality, Quality::Low);
        assert_eq!(preferences.stream_for("laptop").quality, Quality::Auto);

        preferences.set_stream_for("phone", default_stream());
        assert!(preferences.devices.is_empty());
        assert_eq!(preferences.stream_for("phone").quality, Quality::Auto);
    }

    /// A custom tier without a bitrate would ask the host for zero kbps, and a
    /// bitrate the host does not take is refused on the wire — so the stored
    /// value is always one the host accepts.
    #[test]
    fn a_custom_tier_keeps_a_bitrate_the_host_accepts() {
        let mut stream = default_stream();
        stream.quality = Quality::Custom;
        stream.bitrate_kbps = 0;
        assert_eq!(sane(stream).bitrate_kbps, MIN_CUSTOM_KBPS);

        stream.bitrate_kbps = 90_000;
        assert_eq!(sane(stream).bitrate_kbps, 90_000);

        stream.bitrate_kbps = MAX_CUSTOM_MBPS * 10_000;
        assert_eq!(sane(stream).bitrate_kbps, MAX_CUSTOM_MBPS * 1_000);

        stream.quality = Quality::High;
        assert_eq!(sane(stream).bitrate_kbps, 0);
    }

    /// Default is the host's codec choice, and an explicit codec choice is kept.
    #[test]
    fn codec_choice_defaults_to_auto_and_keeps_explicit_picks() {
        assert_eq!(sane(default_stream()).codec, None);
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            let mut stream = default_stream();
            stream.codec = Some(codec);
            assert_eq!(sane(stream).codec, Some(codec));
            assert_eq!(
                Preferences::default().clean_stream(stream).codec,
                Some(codec)
            );
        }
    }

    /// 4:4:4 and the lossless tier are offered only when the software lossless
    /// decoder switch is on; lossless implies full chroma.
    #[test]
    fn lossless_needs_the_software_444_switch() {
        let mut stream = default_stream();
        stream.quality = Quality::Lossless;
        assert_eq!(sane(stream).quality, Quality::Lossless);
        assert_eq!(
            Preferences::default().clean_stream(stream).quality,
            Quality::Ultra
        );
        let enabled = Preferences {
            lossless444: true,
            ..Default::default()
        };
        let clean = enabled.clean_stream(stream);
        assert_eq!(clean.quality, Quality::Lossless);
        assert!(clean.chroma444);
    }

    /// 自动 is 0 frames per second on disk — what the page reads back as
    /// follow-screen — and values above the host's ceiling are clamped.
    #[test]
    fn frame_rate_limits_keep_auto_zero() {
        let mut stream = default_stream();
        stream.fps = 0;
        assert_eq!(sane(stream).fps, 0, "the page reads 0 as 自动");
        stream.fps = 1_000;
        assert_eq!(sane(stream).fps, FOLLOW_SCREEN_FPS);
    }

    /// Signing out forgets the session, not the transport the user chose.
    #[test]
    fn signing_out_keeps_the_transport() {
        let mut preferences = Preferences::default();
        preferences.signed_in_with("https://a", "alice", "token");
        let mut stream = default_stream();
        stream.fps = 30;
        preferences.set_stream_for("phone", stream);
        preferences.sign_out();
        assert!(preferences.signed_in().is_none());
        assert_eq!(preferences.stream_for("phone").fps, 30);
    }

    /// An unreadable file must not stop the app from starting.
    #[test]
    fn an_unreadable_file_falls_back_to_the_defaults() {
        let (store, dir) = in_memory();
        std::fs::write(dir.path().join("preferences.json"), b"{ not json").expect("write");
        assert_eq!(store.load().stream, default_stream());
    }
}

/// A scratch directory for the tests that write files.
#[cfg(test)]
mod tempdir {
    pub struct Dir(std::path::PathBuf);

    impl Dir {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "yonder-android-prefs-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
        pub fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod gesture_pref_tests {
    use super::Preferences;

    #[test]
    fn gesture_preferences_default_on_and_backfill_missing_json() {
        let p = Preferences::default();
        assert!(p.smart_gestures && p.two_finger_right && p.gesture_haptics);
        let old: Preferences = serde_json::from_str("{}").expect("defaults from empty json");
        assert!(old.smart_gestures && old.two_finger_right && old.gesture_haptics);
    }
}
