//! What the controller remembers between launches: the session it signed in
//! with, and the transport every device starts at.
//!
//! The transport is the protocol's own [`StreamSettings`] — the exact type
//! `session.start` carries — so the saved file, the settings page and the
//! offer cannot drift apart.

use crate::secret_store::{SecretStore, default_secret_store};
use crate::ui::devices::DeviceRow;
use anyhow::{Context, Result, ensure};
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
    /// Empty or whitespace tokens and unreadable Keystore entries are errors.
    pub fn token(&self) -> Result<String> {
        self.token_with(default_secret_store().as_ref())
    }

    pub fn token_with(&self, store: &dyn SecretStore) -> Result<String> {
        let raw = if self.keyring {
            store
                .get(SESSION_TOKEN_ENTRY)
                .map_err(anyhow::Error::new)?
                .context("Android Keystore has no session token")?
        } else {
            self.token.clone()
        };
        let token = raw.trim();
        ensure!(!token.is_empty(), "saved session token is empty");
        Ok(token.to_owned())
    }
}

/// The Keystore entry the login token is filed under.
const SESSION_TOKEN_ENTRY: &str = crate::secret_store::SESSION_TOKEN_ENTRY;

/// Non-sensitive cached copy of one device row for offline cold starts.
/// Lives here (not on `DeviceRow`) so `src/ui/` stays free of serde for
/// `tools/ui-preview`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CachedDevice {
    pub alias: String,
    pub platform: String,
    pub status: String,
    pub device_id: String,
    pub current: bool,
    pub shared: bool,
    pub version: String,
    pub owner: String,
}

impl From<&DeviceRow> for CachedDevice {
    fn from(row: &DeviceRow) -> Self {
        Self {
            alias: row.alias.clone(),
            platform: row.platform.clone(),
            status: row.status.clone(),
            device_id: row.device_id.clone(),
            current: row.current,
            shared: row.shared,
            version: row.version.clone(),
            owner: row.owner.clone(),
        }
    }
}

impl From<&CachedDevice> for DeviceRow {
    fn from(row: &CachedDevice) -> Self {
        Self {
            alias: row.alias.clone(),
            platform: row.platform.clone(),
            status: row.status.clone(),
            device_id: row.device_id.clone(),
            current: row.current,
            shared: row.shared,
            version: row.version.clone(),
            owner: row.owner.clone(),
        }
    }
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
    /// Trackpad cursor sensitivity multiplier (0.5..=3.0, default 1.0).
    pub trackpad_sensitivity: f32,
    /// Trackpad acceleration curve code (0 linear, 1 standard, 2 high).
    pub trackpad_accel: u8,
    /// Trackpad two-finger scroll direction: false = Windows (default), true = Mac natural.
    pub trackpad_natural_scroll: bool,
    /// Smart two-finger recognition (pinch local zoom vs parallel scroll);
    /// false keeps legacy two-finger drag = wheel and instant two-finger tap.
    pub smart_gestures: bool,
    /// Two-finger tap opens the remote right-click menu (after a short window
    /// that lets a two-finger double tap zoom instead).
    pub two_finger_right: bool,
    /// Light phone haptics on pinch lock and drag arming.
    pub gesture_haptics: bool,
    /// How the phone's keyboard gets text across: true types straight into
    /// the remote caret, false collects a string in a field and sends it
    /// whole. Also a habit, so it is kept the same way.
    pub direct_typing: bool,
    /// Secure-keyboard compatibility mode for the local sign-in password:
    /// inputType stays plain text (no `0x90` visible-password variation) while
    /// local masking and cut/copy restrictions stay enforced.
    pub secure_keyboard_compat: bool,
    /// Playback volume in percent (0..=200, 100 = unity gain).
    pub audio_volume: u8,
    pub audio_muted: bool,
    /// Keep playing remote audio after the app leaves the foreground. Off by
    /// default: backgrounding suspends playback and abandons audio focus.
    pub background_audio: bool,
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
    /// Last non-sensitive server address and username, kept across sign-out so
    /// a fresh launch can prefill them. Password is never saved here.
    pub last_server: String,
    pub last_username: String,
    /// Explicitly trusted certificate pins: canonical origin -> lower-case hex
    /// SHA-256. Never protocol state and never populated by `local-test-tls`.
    pub certificate_pins: BTreeMap<String, String>,
    /// Non-sensitive cached device list and last successful sync time (Unix ms)
    /// for offline mode when the server cannot be reached at cold start.
    pub cached_devices: Vec<CachedDevice>,
    pub last_synced_at: i64,
    /// Canonical origin the cached device list belongs to.
    pub cached_devices_server: String,
    /// UI appearance preference: `"system"`, `"dark"` or `"light"`.
    #[serde(default = "default_theme_pref_str")]
    pub theme: String,
    /// UI language preference: `"system"`, `"zh-CN"` or `"en"` (normalized on load).
    #[serde(
        default = "default_language_pref_str",
        deserialize_with = "deserialize_language_pref"
    )]
    pub language: String,
    /// Allow direct remote touch during accessibility touch exploration (default false: isolate first).
    #[serde(default)]
    pub allow_remote_touch_with_a11y: bool,
}

fn default_language_pref_str() -> String {
    "system".to_owned()
}

fn deserialize_language_pref<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    Ok(crate::i18n::normalize_language_pref(&s).to_owned())
}

fn default_theme_pref_str() -> String {
    "system".to_owned()
}

/// The transport a phone starts at: automatic quality, the link decides the
/// tier and re-decides as its estimate moves; frames give way before pixels,
/// which reads better on a small screen than a stutter.
pub fn clean_trackpad_sensitivity(v: f32) -> f32 {
    crate::ui::trackpad::clean_sensitivity(v)
}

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
            trackpad_sensitivity: 1.0,
            trackpad_accel: 1,
            trackpad_natural_scroll: false,
            smart_gestures: true,
            two_finger_right: true,
            gesture_haptics: true,
            direct_typing: true,
            secure_keyboard_compat: false,
            audio_volume: 100,
            audio_muted: false,
            background_audio: false,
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
            last_server: String::new(),
            last_username: String::new(),
            certificate_pins: BTreeMap::new(),
            cached_devices: Vec::new(),
            last_synced_at: 0,
            cached_devices_server: String::new(),
            theme: default_theme_pref_str(),
            language: default_language_pref_str(),
            allow_remote_touch_with_a11y: false,
        }
    }
}

impl Preferences {
    /// The transport this device starts at.
    pub fn theme_choice(&self) -> crate::ui::theme::ThemeChoice {
        crate::ui::theme::ThemeChoice::from_pref_str(&self.theme)
    }

    pub fn set_theme_choice(&mut self, choice: crate::ui::theme::ThemeChoice) {
        self.theme = choice.pref_id().to_owned();
    }

    pub fn set_language_choice(&mut self, value: &str) {
        self.language = crate::i18n::normalize_language_pref(value).to_owned();
    }

    pub fn language_pref(&self) -> &'static str {
        crate::i18n::normalize_language_pref(&self.language)
    }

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

    /// Forget the login but keep transport choices, `last_server`,
    /// `last_username`, certificate pins and the offline device cache.
    pub fn sign_out(&mut self) {
        self.sign_out_with(default_secret_store().as_ref());
    }

    pub fn sign_out_with(&mut self, store: &dyn SecretStore) {
        self.clear_token_with(store);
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
        self.signed_in_with_store(server, username, token, default_secret_store().as_ref())
    }

    pub fn signed_in_with_store(
        &mut self,
        server: &str,
        username: &str,
        token: &str,
        store: &dyn SecretStore,
    ) -> SavedSession {
        let keyring = !token.trim().is_empty() && store.set(SESSION_TOKEN_ENTRY, token).is_ok();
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
        self.last_server = server.to_owned();
        self.last_username = username.trim().to_owned();
        session
    }

    /// Drop the token everywhere: the file, and the Keystore entry the file
    /// pointed at. A revoked token left in the Keystore is still a live secret
    /// on the device, so signing out removes it rather than orphaning it.
    pub fn clear_token(&mut self) {
        self.clear_token_with(default_secret_store().as_ref());
    }

    pub fn clear_token_with(&mut self, store: &dyn SecretStore) {
        if let Err(error) = store.delete(SESSION_TOKEN_ENTRY) {
            log::warn!("could not clear the Android Keystore token: {error}");
        }
        if let Some(session) = &mut self.session {
            session.token.clear();
            session.keyring = false;
        }
    }

    /// Look up a pin by canonical origin (or a raw address that parses to it).
    pub fn pin_for(&self, address_or_origin: &str) -> Option<&str> {
        let origin = crate::cert_pin::canonical_origin(address_or_origin).ok()?;
        self.certificate_pins.get(&origin).map(String::as_str)
    }

    /// Explicit user-confirmed pin storage by canonical origin. Returns the
    /// canonical origin key used.
    pub fn set_pin_for(&mut self, address_or_origin: &str, sha256: &str) -> Result<String> {
        let origin = crate::cert_pin::canonical_origin(address_or_origin)?;
        let normalized =
            crate::cert_pin::normalize_sha256(sha256).context("invalid SHA-256 pin")?;
        self.certificate_pins.insert(origin.clone(), normalized);
        Ok(origin)
    }

    pub fn remove_pin_for(&mut self, address_or_origin: &str) -> bool {
        if let Ok(origin) = crate::cert_pin::canonical_origin(address_or_origin) {
            self.certificate_pins.remove(&origin).is_some()
        } else {
            self.certificate_pins.remove(address_or_origin).is_some()
        }
    }

    pub fn cache_devices(&mut self, server_origin: &str, rows: &[DeviceRow], synced_at_ms: i64) {
        self.cached_devices = rows.iter().map(CachedDevice::from).collect();
        self.cached_devices_server = server_origin.to_owned();
        self.last_synced_at = synced_at_ms;
    }

    pub fn has_cached_devices_for(&self, server_origin: &str) -> bool {
        self.last_synced_at > 0 && self.cached_devices_server == server_origin
    }

    pub fn cached_rows_for(&self, server_origin: &str) -> Vec<DeviceRow> {
        if !self.has_cached_devices_for(server_origin) {
            return Vec::new();
        }
        self.cached_devices.iter().map(DeviceRow::from).collect()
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
pub(crate) mod tempdir {
    pub(crate) struct Dir(std::path::PathBuf);

    impl Dir {
        pub(crate) fn new() -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "yonder-android-prefs-{}-{:?}-{seq}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
        pub(crate) fn path(&self) -> &std::path::Path {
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
mod trackpad_pref_tests {
    use super::*;

    #[test]
    fn trackpad_prefs_default_clamp_and_roundtrip() {
        let old: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(old.trackpad_sensitivity, 1.0);
        assert_eq!(old.trackpad_accel, 1);
        assert!(!old.trackpad_natural_scroll);
        assert_eq!(clean_trackpad_sensitivity(f32::NAN), 1.0);
        assert_eq!(clean_trackpad_sensitivity(9.0), 3.0);
        assert_eq!(clean_trackpad_sensitivity(0.1), 0.5);

        let mut p = Preferences::default();
        p.trackpad_sensitivity = 1.85;
        p.trackpad_accel = 2;
        p.trackpad_natural_scroll = true;
        let json = serde_json::to_string(&p).unwrap();
        let back: Preferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back.trackpad_sensitivity, 1.85);
        assert_eq!(back.trackpad_accel, 2);
        assert!(back.trackpad_natural_scroll);

        let dir = tempdir::Dir::new();
        let store = Store::new(dir.path());
        store.save(&p).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.trackpad_sensitivity, 1.85);
        assert!(loaded.trackpad_natural_scroll);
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

#[cfg(test)]
mod credential_pin_tests {
    use super::*;
    use crate::secret_store::{DEVICE_KEY_ENTRY, FakeSecretStore, SESSION_TOKEN_ENTRY};

    #[test]
    fn last_server_and_username_survive_sign_out_and_disk_reload() {
        let dir = tempdir::Dir::new();
        let store = Store::new(dir.path());
        let keystore = FakeSecretStore::new();
        let mut prefs = Preferences::default();
        prefs.signed_in_with_store(
            "https://yonder.example.com:8443",
            "alice",
            "secret-token-xyz",
            &keystore,
        );
        store.save(&prefs).unwrap();
        // Token is in Keystore (Fake), never written to preferences.json.
        let raw = std::fs::read_to_string(dir.path().join("preferences.json")).unwrap();
        assert!(!raw.contains("secret-token-xyz"));
        assert_eq!(
            keystore.peek(SESSION_TOKEN_ENTRY).as_deref(),
            Some("secret-token-xyz")
        );

        prefs.sign_out_with(&keystore);
        assert_eq!(
            keystore.peek(SESSION_TOKEN_ENTRY),
            None,
            "Keystore token removed"
        );
        store.save(&prefs).unwrap();
        let loaded = store.load();
        assert!(loaded.signed_in().is_none());
        assert_eq!(loaded.last_server, "https://yonder.example.com:8443");
        assert_eq!(loaded.last_username, "alice");
    }

    #[test]
    fn empty_or_unreadable_tokens_are_rejected() {
        let keystore = FakeSecretStore::new();
        let plain_empty = SavedSession {
            server: "https://a".into(),
            username: "u".into(),
            token: "  ".into(),
            keyring: false,
        };
        assert!(plain_empty.token_with(&keystore).is_err());

        let in_ks = SavedSession {
            server: "https://a".into(),
            username: "u".into(),
            token: String::new(),
            keyring: true,
        };
        assert!(
            in_ks.token_with(&keystore).is_err(),
            "missing Keystore entry"
        );
        keystore.insert(SESSION_TOKEN_ENTRY, "");
        assert!(in_ks.token_with(&keystore).is_err(), "empty Keystore entry");
        keystore.insert(SESSION_TOKEN_ENTRY, "tok-ok");
        assert_eq!(in_ks.token_with(&keystore).unwrap(), "tok-ok");
        keystore
            .fail_get
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(in_ks.token_with(&keystore).is_err(), "Keystore read error");
    }

    #[test]
    fn pins_use_canonical_origin_and_offline_cache_is_origin_scoped() {
        let mut prefs = Preferences::default();
        assert_eq!(
            prefs
                .set_pin_for("Example.COM:8443/path", &("AB:".repeat(31) + "AB"))
                .unwrap(),
            "https://example.com:8443"
        );
        assert!(prefs.pin_for("https://EXAMPLE.com:8443/other").is_some());
        assert!(prefs.pin_for("https://example.com").is_none());
        assert!(prefs.set_pin_for("https://example.com", "short").is_err());
        assert!(
            prefs
                .set_pin_for("http://example.com", &"ab".repeat(32))
                .is_err()
        );
        assert!(prefs.remove_pin_for("EXAMPLE.COM:8443"));
        assert!(prefs.certificate_pins.is_empty());

        let row = DeviceRow {
            alias: "Desk".into(),
            platform: "Windows".into(),
            status: "online".into(),
            device_id: "a1b2c3d4e5f6g7h8".into(),
            ..Default::default()
        };
        prefs.cache_devices("https://a.example", &[row], 1_700_000_000_000);
        assert!(prefs.has_cached_devices_for("https://a.example"));
        assert!(!prefs.has_cached_devices_for("https://b.example"));
        assert_eq!(
            prefs.cached_rows_for("https://a.example")[0].device_id,
            "a1b2c3d4e5f6g7h8"
        );
        let json = serde_json::to_string(&prefs).unwrap();
        let back: Preferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back.last_synced_at, 1_700_000_000_000);
        assert_eq!(back.cached_devices[0].alias, "Desk");
        assert_eq!(DEVICE_KEY_ENTRY, "device-key");
    }
}

#[cfg(test)]
mod w14_theme_prefs_tests {
    use super::*;
    use crate::ui::theme::ThemeChoice;

    #[test]
    fn theme_defaults_and_serde_roundtrip_and_invalid_fallback() {
        let p: Preferences = serde_json::from_str("{}").expect("empty json");
        assert_eq!(p.theme, "system");
        assert_eq!(p.theme_choice(), ThemeChoice::System);
        assert_eq!(Preferences::default().theme, "system");

        for (choice, id) in [
            (ThemeChoice::Dark, "dark"),
            (ThemeChoice::Light, "light"),
            (ThemeChoice::System, "system"),
        ] {
            let mut p = Preferences::default();
            p.set_theme_choice(choice);
            assert_eq!(p.theme, id);
            let json = serde_json::to_string(&p).unwrap();
            let back: Preferences = serde_json::from_str(&json).unwrap();
            assert_eq!(back.theme, id);
            assert_eq!(back.theme_choice(), choice);
        }

        for bad in ["neon", "DARK", "", "auto"] {
            let mut p = Preferences::default();
            p.theme = bad.to_owned();
            assert_eq!(p.theme_choice(), ThemeChoice::System);
        }
        let only_bad: Preferences = serde_json::from_str(r#"{"theme":"neon"}"#).unwrap();
        assert_eq!(only_bad.theme_choice(), ThemeChoice::System);
    }

    #[test]
    fn theme_store_persists_across_reload() {
        let dir = std::env::temp_dir().join(format!("fw-w14-prefs-theme-{}", uuid::Uuid::new_v4()));
        let store = Store::new(&dir);
        for choice in [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System] {
            let mut prefs = Preferences::default();
            prefs.set_theme_choice(choice);
            store.save(&prefs).expect("save prefs");
            let loaded = store.load();
            assert_eq!(loaded.theme_choice(), choice);
            assert_eq!(loaded.theme, choice.pref_id());
        }
        let disk = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(disk.contains("\"theme\": \"system\""), "disk json: {disk}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod w14_language_prefs_tests {
    use super::*;

    #[test]
    fn language_default_serde_and_normalization() {
        let p: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(p.language, "system");
        assert_eq!(p.language_pref(), "system");
        for (input, want) in [
            ("system", "system"),
            ("zh-CN", "zh-CN"),
            ("zh-cn", "zh-CN"),
            ("en", "en"),
            ("fr", "system"),
            ("", "system"),
        ] {
            let mut p = Preferences::default();
            p.set_language_choice(input);
            assert_eq!(p.language, want);
            assert_eq!(p.language_pref(), want);
            let json = serde_json::to_string(&p).unwrap();
            let back: Preferences = serde_json::from_str(&json).unwrap();
            assert_eq!(back.language, want);
        }
        let bad: Preferences = serde_json::from_str(r#"{"language":"neon"}"#).unwrap();
        assert_eq!(bad.language, "system");
    }

    #[test]
    fn language_store_persists_across_reload() {
        let dir = std::env::temp_dir().join(format!("fw-w14-prefs-lang-{}", uuid::Uuid::new_v4()));
        let store = Store::new(&dir);
        for val in ["zh-CN", "en", "system"] {
            let mut prefs = Preferences::default();
            prefs.set_language_choice(val);
            store.save(&prefs).expect("save prefs");
            let loaded = store.load();
            assert_eq!(loaded.language, val);
        }
        let disk = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(
            disk.contains("\"language\": \"system\""),
            "disk json: {disk}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
