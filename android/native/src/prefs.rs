//! What the controller remembers between launches: the session it signed in
//! with, and the transport every device starts at.
//!
//! The transport is the protocol's own [`StreamSettings`] — the exact type
//! `session.start` carries — so the saved file, the settings page and the
//! offer cannot drift apart.

use anyhow::{Context, Result};
use farwing_protocol::session::{Codec, Quality, StreamSettings, WeakNetwork};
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
#[serde(default, deny_unknown_fields)]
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
    keyring::Entry::new("cool.cnb.farwing", TOKEN_ENTRY).context("open Android Keystore entry")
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

#[cfg(not(target_os = "android"))]
fn store_token(_token: &str) -> Result<()> {
    anyhow::bail!("Android Keystore unavailable")
}

#[cfg(not(target_os = "android"))]
fn load_token() -> Result<Option<String>> {
    Ok(None)
}

/// Everything the app restores on launch.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub session: Option<SavedSession>,
    /// What a session starts at until a device says otherwise.
    pub stream: StreamSettings,
    /// Per-device overrides: a phone on cellular wants a different tier than
    /// the same phone on Wi-Fi.
    pub devices: BTreeMap<String, StreamSettings>,
}

/// The transport a phone starts at: automatic quality, the link decides the
/// tier and re-decides as its estimate moves; frames give way before pixels,
/// which reads better on a small screen than a stutter.
pub fn default_stream() -> StreamSettings {
    StreamSettings {
        quality: Quality::Auto,
        bitrate_kbps: 0,
        fps: 60,
        codec: Some(Codec::H264),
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
        let stream = sane(stream);
        if stream == self.stream {
            self.devices.remove(device_id);
        } else {
            self.devices.insert(device_id.to_owned(), stream);
        }
        stream
    }

    /// Forget the login but keep the transport choices.
    pub fn sign_out(&mut self) {
        self.session = None;
    }

    pub fn signed_in(&self) -> Option<&SavedSession> {
        self.session
            .as_ref()
            .filter(|session| !session.server.is_empty())
    }

    /// Record a successful sign-in. `keyring` says whether Keystore took the
    /// token, in which case the file keeps none.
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

    pub fn clear_token(&mut self) {
        if let Some(session) = &mut self.session {
            session.token.clear();
            session.keyring = false;
        }
    }
}

/// Keep a setting the host can act on: a custom bitrate without a value would
/// be a request for zero, and a tier outside the enum is refused on the wire.
pub fn sane(stream: StreamSettings) -> StreamSettings {
    let mut stream = stream;
    stream.fps = stream.fps.clamp(1, 240);
    if stream.quality == Quality::Custom {
        stream.bitrate_kbps = stream.bitrate_kbps.clamp(1, MAX_CUSTOM_MBPS * 1_000);
    } else {
        stream.bitrate_kbps = 0;
    }
    stream.chroma444 = false;
    stream.hdr = false;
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
        std::fs::write(&self.path, bytes).context("write Android preferences")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(stream.codec, Some(Codec::H264));
        assert!(stream.cursor);
    }

    /// Signing in again after a relaunch is the point of the file: it comes
    /// back with the same server and account.
    #[test]
    fn the_session_survives_a_round_trip() {
        let (store, _dir) = in_memory();
        let mut preferences = Preferences::default();
        preferences.signed_in_with("https://farwing.example.com:8443", "alice", "token-1");
        store.save(&preferences).expect("save");

        let loaded = store.load();
        let session = loaded.signed_in().expect("a saved session");
        assert_eq!(session.server, "https://farwing.example.com:8443");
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

    /// A custom tier without a bitrate would ask the host for zero kbps.
    #[test]
    fn a_custom_tier_keeps_a_bitrate() {
        let mut stream = default_stream();
        stream.quality = Quality::Custom;
        stream.bitrate_kbps = 0;
        assert_eq!(sane(stream).bitrate_kbps, 1);

        stream.bitrate_kbps = 90_000;
        assert_eq!(sane(stream).bitrate_kbps, 90_000);

        stream.quality = Quality::High;
        assert_eq!(sane(stream).bitrate_kbps, 0);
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
                "farwing-android-prefs-{}-{:?}",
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
