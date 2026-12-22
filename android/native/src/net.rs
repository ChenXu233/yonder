//! Android Keystore identity and UI projection of the shared account/session APIs.
use crate::{control::ControlChannel, ui::devices::DeviceRow, video_output};
use anyhow::{Context, Result, bail, ensure};
use farwing_client_core::features::stream_control::controller::{
    StreamControlPreferences, StreamControlSettings, StreamQuality, handle::StreamControlHandle,
};
use farwing_client_core::{
    account::{
        api::{ApiFailure, ClientIdentity, DeviceInfo, DeviceList, ServerApi},
        server::ServerConfig,
    },
    session::{
        presence,
        signal::{SignalRole, SignalSession, SocketState},
    },
};
use farwing_protocol::crypto::{self, DeviceKey};
use farwing_protocol::{Platform, api};
use reqwest::{
    Method,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

mod rtc;
pub(crate) use rtc::clipboard;
pub use rtc::controller_connect;

const USER_AGENT: &str = concat!(
    env!("ANDROID_LABEL"),
    "/",
    env!("CARGO_PKG_VERSION"),
    " (android; controller)"
);

pub struct LoginResult {
    pub devices: Vec<DeviceRow>,
    pub server: String,
    pub access_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedIdentity {
    client_id: String,
    /// Legacy plaintext seed. Emptied after a successful Keystore migration.
    #[serde(default)]
    key: String,
    /// The seed lives in Android Keystore under this app's entry.
    #[serde(default)]
    keyring: bool,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    server: String,
}

impl SavedIdentity {
    fn load_or_create(data_dir: Option<&Path>) -> Result<Self> {
        let path = data_dir.map(|dir| dir.join("identity.json"));
        if let Some(path) = &path
            && path.is_file()
        {
            let bytes = std::fs::read(path).context("read Android identity")?;
            let mut identity: Self =
                serde_json::from_slice(&bytes).context("parse Android identity")?;
            identity.migrate_to_keyring(path)?;
            return Ok(identity);
        }

        let key = DeviceKey::generate();
        let seed = key.seed();
        let stored = store_keyring(&seed).is_ok();
        if !stored {
            log::warn!("Android Keystore unavailable; keeping the seed in private app files");
        }
        let identity = Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            key: if stored {
                String::new()
            } else {
                crypto::b64(&seed)
            },
            keyring: stored,
            device_id: String::new(),
            server: String::new(),
        };
        if let Some(path) = &path {
            save_identity(path, &identity)?;
        }
        Ok(identity)
    }

    fn key(&self) -> Result<DeviceKey> {
        let encoded = if self.keyring {
            load_keyring()?.context("Android Keystore has no device key")?
        } else {
            self.key.clone()
        };
        let seed: [u8; 32] = crypto::unb64(&encoded)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .context("saved Android device key is invalid")?;
        Ok(DeviceKey::from_seed(&seed))
    }

    fn migrate_to_keyring(&mut self, path: &Path) -> Result<()> {
        if self.keyring || self.key.is_empty() {
            return Ok(());
        }
        let seed: [u8; 32] = crypto::unb64(&self.key)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .context("legacy Android device key is invalid")?;
        if let Err(error) = store_keyring(&seed) {
            log::warn!("Android Keystore migration failed: {error:#}");
            return Ok(());
        }
        self.key.clear();
        self.keyring = true;
        save_identity(path, self)?;
        log::info!("Android device key migrated to Keystore");
        Ok(())
    }
}

#[cfg(target_os = "android")]
fn keyring_entry() -> Result<keyring::Entry> {
    keyring::Entry::new(env!("ANDROID_PACKAGE"), "device-key")
        .context("open Android Keystore entry")
}

#[cfg(target_os = "android")]
fn store_keyring(seed: &[u8; 32]) -> Result<()> {
    keyring_entry()?
        .set_password(&crypto::b64(seed))
        .context("store Android Keystore secret")
}

#[cfg(target_os = "android")]
fn load_keyring() -> Result<Option<String>> {
    match keyring_entry()?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("read Android Keystore secret"),
    }
}

#[cfg(not(target_os = "android"))]
fn store_keyring(_seed: &[u8; 32]) -> Result<()> {
    bail!("Android Keystore unavailable")
}

#[cfg(not(target_os = "android"))]
fn load_keyring() -> Result<Option<String>> {
    Ok(None)
}

fn save_identity(path: &Path, identity: &SavedIdentity) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create Android identity directory")?;
    }
    let bytes = serde_json::to_vec(identity).context("encode Android identity")?;
    std::fs::write(path, bytes).context("write Android identity")
}

impl SavedIdentity {
    fn client(&self) -> Result<ClientIdentity> {
        ClientIdentity::new(&self.client_id, &self.device_id, &self.key()?.seed())
    }
}

// Android has no standard OpenSSL CA bundle. Supply the Mozilla roots as PEM
// to the shared HTTPS/WSS verifier, including on devices without native roots.
fn roots() -> String {
    use base64::Engine as _;
    static PEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PEM.get_or_init(|| {
        let mut pem = String::new();
        for cert in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
            pem.push_str("-----BEGIN CERTIFICATE-----\n");
            base64::engine::general_purpose::STANDARD.encode_string(cert, &mut pem);
            pem.push_str("\n-----END CERTIFICATE-----\n");
        }
        pem
    })
    .clone()
}

async fn server_config(address: &str) -> Result<ServerConfig> {
    #[cfg(feature = "local-test-tls")]
    {
        let server = ServerConfig::new(address, None, None)?;
        if matches!(server.host(), "localhost" | "127.0.0.1" | "[::1]") {
            let probe = farwing_client_core::account::server::probe_certificate(address).await?;
            return ServerConfig::new(address, Some(&probe.sha256), None);
        }
    }
    ServerConfig::new(address, None, Some(roots()))
}

async fn account(address: &str, token: &str, dir: Option<&Path>) -> Result<ServerApi> {
    let server = server_config(address).await?;
    let identity = SavedIdentity::load_or_create(dir)?;
    ensure!(!identity.device_id.is_empty(), "设备尚未注册");
    authenticated(&server, &identity, token)
}

fn authenticated(
    server: &ServerConfig,
    identity: &SavedIdentity,
    token: &str,
) -> Result<ServerApi> {
    let mut api = ServerApi::for_identity(server, identity.client()?)?;
    api.set_access_token(Some(token))?;
    Ok(api)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn base_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static(farwing_protocol::headers::PROTOCOL),
        HeaderValue::from(farwing_protocol::PROTOCOL_VERSION),
    );
    headers.insert(
        HeaderName::from_static(farwing_protocol::headers::REQUEST_ID),
        HeaderValue::from_str(&uuid::Uuid::new_v4().to_string()).expect("UUID header"),
    );
    headers
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "Windows",
        Platform::Linux => "Linux",
        Platform::Macos => "macOS",
        Platform::Android => "Android",
        Platform::Ios => "iOS",
        Platform::Web => "Web",
        Platform::Unknown => "未知",
    }
}

fn device_row(device: DeviceInfo, current: bool, shared: bool) -> DeviceRow {
    DeviceRow {
        alias: if device.alias.is_empty() {
            device.device_id.clone()
        } else {
            device.alias
        },
        platform: platform_name(device.platform).to_owned(),
        // The raw status (`online` / `offline`); the UI maps it to a word.
        status: if device.status == api::STATUS_ONLINE {
            "online".to_owned()
        } else {
            "offline".to_owned()
        },
        device_id: device.device_id,
        current,
        shared,
        version: device.version_name,
        owner: device
            .owner
            .map(|owner| owner.display_name().to_owned())
            .unwrap_or_default(),
    }
}

fn device_rows(list: DeviceList) -> Vec<DeviceRow> {
    let mut rows = vec![device_row(list.current_device, true, false)];
    rows.extend(
        list.devices
            .into_iter()
            .map(|d| device_row(d, false, false)),
    );
    rows.extend(list.shared.into_iter().map(|d| device_row(d, false, true)));
    // This installation first, then online devices, then by name: the same
    // order the desktop's "online first" list uses.
    rows.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then_with(|| (b.status == "online").cmp(&(a.status == "online")))
            .then_with(|| a.alias.to_lowercase().cmp(&b.alias.to_lowercase()))
    });
    rows
}

/// Register this installation if needed, sign in, and fetch the device list.
pub async fn login(
    server: &str,
    username: &str,
    password: &str,
    data_dir: Option<PathBuf>,
) -> Result<LoginResult> {
    let server = server_config(server).await?;
    let base = server.origin().to_owned();
    if username.trim().is_empty() {
        bail!("用户名为空");
    }
    if password.is_empty() {
        bail!("密码为空");
    }

    let mut identity = SavedIdentity::load_or_create(data_dir.as_deref())?;
    // Registration in client-core requires a NativeIdentity store, not an
    // externally provided installation ID and Keystore seed. Keep the Android
    // storage contract and only bootstrap this one unsigned endpoint here.
    let registration_stale = identity.device_id.is_empty() || identity.server != base;
    if registration_stale {
        let key = identity.key()?;
        let public_key = key.public_key();
        let timestamp = now_ms();
        let request = api::DeviceInitRequest {
            installation_id: identity.client_id.clone(),
            name: "Android controller".to_owned(),
            platform: Platform::Android,
            os: "Android".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            public_key: public_key.clone(),
            timestamp,
            proof: key.sign(&crypto::init_proof_message(&public_key, timestamp)),
            capabilities: Vec::new(),
            policy: api::DevicePolicy::default(),
            hardware: None,
        };
        let body = serde_json::to_vec(&request).context("encode device registration")?;
        let client = farwing_net::tls::http_client()
            .tls_backend_preconfigured((*server.tls(true)?).clone())
            .user_agent(USER_AGENT)
            .https_only(true)
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let response = farwing_net::http::send(
            &client,
            Method::POST,
            server.url(api::path::DEVICE_INIT),
            base_headers(),
            Some((body.into(), "application/json")),
            Duration::from_secs(30),
        )
        .await
        .context("register Android device")?;
        ensure!(
            response.status.is_success(),
            "注册设备失败：HTTP {}",
            response.status
        );
        let response: api::DeviceInitResponse = serde_json::from_slice(&response.body)?;
        farwing_client_core::session::signal::identity::check_key(
            &response.device_id,
            &key.public_key(),
        )?;
        identity.device_id = response.device_id;
        identity.server = base.clone();
        if let Some(dir) = &data_dir {
            save_identity(&dir.join("identity.json"), &identity)?;
        }
    }

    let mut api = ServerApi::for_identity(&server, identity.client()?)?;
    let access_token = api.login(username.trim(), password).await?.access_token;
    api.set_access_token(Some(&access_token))?;
    let devices = device_rows(api.list_devices().await?);
    Ok(LoginResult {
        devices,
        server: base,
        access_token,
    })
}

pub async fn list_devices(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
) -> Result<Vec<DeviceRow>> {
    let api = account(server, token, data_dir.as_deref()).await?;
    Ok(device_rows(api.list_devices().await?))
}

/// Why restoring a saved login failed.
pub enum RestoreError {
    /// The server refused the token: it was revoked, or the device was
    /// removed. The saved session is worth nothing now.
    Rejected(String),
    /// The server could not be reached, or answered with something else. The
    /// session may be fine; the app shows the sign-in card with the reason.
    Unreachable(String),
}

/// Sign in again with a saved token: the server's `/me` proves the token
/// still belongs to this device and account, then the device list follows.
pub async fn restore(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
) -> std::result::Result<Vec<DeviceRow>, RestoreError> {
    let unavailable = |e: anyhow::Error| RestoreError::Unreachable(format!("{e:#}"));
    let identity = SavedIdentity::load_or_create(data_dir.as_deref()).map_err(unavailable)?;
    if identity.device_id.is_empty() {
        return Err(RestoreError::Rejected("设备尚未注册".to_owned()));
    }
    let config = server_config(server).await.map_err(unavailable)?;
    let api = authenticated(&config, &identity, token).map_err(unavailable)?;
    if let Err(error) = api.me().await {
        if let Some(failure) = error.downcast_ref::<ApiFailure>()
            && matches!(failure.status, 401 | 403)
        {
            return Err(RestoreError::Rejected(format!(
                "登录已失效（HTTP {}），请重新登录。",
                failure.status
            )));
        }
        return Err(unavailable(error));
    }
    api.list_devices()
        .await
        .map(device_rows)
        .map_err(unavailable)
}

async fn keep_online(api: &ServerApi, online: &AtomicBool, retry: &mut Duration) -> Result<()> {
    let ticket = api.presence_ticket().await?;
    *retry = Duration::from_millis(u64::from(ticket.retry_delay_ms).max(1000));
    let mut signal = SignalSession::connect(
        ticket,
        SignalRole::Presence,
        &CancellationToken::new(),
        None,
        async |_| Ok(api.server().clone()),
    )
    .await?;
    let mut state = signal.socket_state();
    let observe = async {
        loop {
            online.store(
                *state.borrow_and_update() == SocketState::Connected,
                Ordering::Relaxed,
            );
            if state.changed().await.is_err() {
                break;
            }
        }
    };
    presence::run_account(&mut signal, observe).await
}

/// Keep the device's presence link alive. The UI reads `online` and the
/// server marks the device online while this task is connected.
pub async fn presence_loop(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    online: Arc<AtomicBool>,
) {
    loop {
        online.store(false, Ordering::Relaxed);
        let mut retry = Duration::from_secs(5);
        let result: Result<()> = async {
            let api = account(&server, &token, data_dir.as_deref()).await?;
            keep_online(&api, &online, &mut retry).await
        }
        .await;
        online.store(false, Ordering::Relaxed);
        if let Err(error) = result {
            log::warn!("presence failed: {error:#}");
        }
        tokio::time::sleep(retry).await;
    }
}

/// Counters the receiving side updates; the reporter reads them.
#[derive(Default)]
pub struct ReceiverCounters {
    received: std::sync::atomic::AtomicU32,
    decoded: std::sync::atomic::AtomicU32,
    rendered: std::sync::atomic::AtomicU32,
    dropped: std::sync::atomic::AtomicU32,
    decode_micros: std::sync::atomic::AtomicU64,
    hud: std::sync::Mutex<String>,
}

impl ReceiverCounters {
    pub fn hud(&self, local: &crate::video_output::Latency) -> String {
        let label = self.hud.lock().unwrap();
        if label.is_empty() {
            return String::new();
        }
        format!("{label}\n本机 {}", local.label())
    }

    pub(crate) fn received(&self) {
        self.received
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn dropped(&self) {
        self.dropped
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn decoded(&self, took: std::time::Duration) {
        self.decoded
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.decode_micros.fetch_add(
            took.as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    pub(crate) fn rendered(&self) {
        self.rendered
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Per-connection options assembled from saved preferences by the UI.
#[derive(Clone, Debug)]
pub struct SessionStartOptions {
    pub stream: farwing_protocol::session::StreamSettings,
    pub clipboard_sync: bool,
    pub clipboard_files: bool,
    pub ten_bit: bool,
    pub lossless444: bool,
}

pub struct ControllerSessionInfo {
    pub video: Option<video_output::Receiver>,
    pub videos: crate::video_tracks::VideoTrackManager,
    /// This controller's receive counters, so the UI can report the frames it
    /// actually shows.
    pub counters: std::sync::Arc<ReceiverCounters>,
    /// What the host reports it holds and sends, as it changes.
    pub transport: std::sync::Arc<TransportChannel>,
    /// The control token and the input frames it unlocks.
    pub control: Option<std::sync::Arc<ControlChannel>>,
    /// The shared performance monitor of the video track.
    pub performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
}

/// The stream this phone asked for, as the shared controller holds it, and
/// the way to ask for another.
///
/// `StreamControlHandle` owns the session-channel stream requests and the
/// host's answers. Its snapshot does not carry the host's `StreamState`
/// verbatim, so the view the pages read is rebuilt from what the snapshot
/// reports: the settings in effect and the rate they resolve to on this
/// screen.
pub struct TransportChannel {
    handle: StreamControlHandle,
    /// Why the last change was refused or could not be sent, in the
    /// interface language; empty after the last change went through.
    error: std::sync::Mutex<String>,
    codec: std::sync::atomic::AtomicI32,
    track_index: std::sync::atomic::AtomicI32,
    /// Tells keep_alive to run ControllerConnection::close gracefully.
    shutdown: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl TransportChannel {
    pub fn new(handle: StreamControlHandle) -> Self {
        Self {
            handle,
            error: std::sync::Mutex::new(String::new()),
            codec: std::sync::atomic::AtomicI32::new(crate::session::Codec::H264 as i32),
            track_index: std::sync::atomic::AtomicI32::new(0),
            shutdown: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn set_shutdown_sender(&self, sender: tokio::sync::oneshot::Sender<()>) {
        if let Ok(mut slot) = self.shutdown.lock() {
            *slot = Some(sender);
        }
    }

    pub(crate) fn set_track_index(&self, track_index: i32) {
        self.track_index
            .store(track_index, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn set_track(
        &self,
        codec: farwing_client_core::media::VideoCodec,
        track_index: i32,
    ) {
        self.codec.store(
            match codec {
                farwing_client_core::media::VideoCodec::H264 => crate::session::Codec::H264,
                farwing_client_core::media::VideoCodec::H265 => crate::session::Codec::Hevc,
                farwing_client_core::media::VideoCodec::Av1 => crate::session::Codec::Av1,
            } as i32,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.track_index
            .store(track_index, std::sync::atomic::Ordering::Relaxed);
    }

    /// Start a graceful session close (keep_alive runs close().await).
    pub fn close_gracefully(&self) {
        if let Ok(mut slot) = self.shutdown.lock()
            && let Some(sender) = slot.take()
        {
            let _ = sender.send(());
        }
    }

    /// What the host last reported: its revision, the tier and rate in effect,
    /// and what it can send at most.
    pub fn state(&self) -> Option<crate::session::StreamState> {
        let snapshot = self.handle.snapshot();
        if !snapshot.hello_answered {
            return None;
        }
        let codec = self.codec.load(std::sync::atomic::Ordering::Relaxed);
        let track = self.track_index.load(std::sync::atomic::Ordering::Relaxed);
        let settings = stream_settings(snapshot.settings, snapshot.local_display, codec);
        let quality = settings.quality;
        let fps = settings.fps;
        Some(crate::session::StreamState {
            revision: snapshot.last_applied_sequence.unwrap_or(0).max(0) as u64,
            settings: Some(settings),
            limits: Some(crate::session::StreamLimits {
                codecs: vec![
                    crate::session::Codec::H264 as i32,
                    crate::session::Codec::Hevc as i32,
                    crate::session::Codec::Av1 as i32,
                ],
                chroma444: snapshot.true_color_supported,
                hdr: snapshot.hdr_supported,
                max_quality: if snapshot.lossless_supported && snapshot.true_color_supported {
                    crate::session::Quality::Lossless as i32
                } else {
                    crate::session::Quality::Ultra as i32
                },
                lossless: snapshot.lossless_supported,
            }),
            tracks: vec![crate::session::TrackState {
                track: track.max(0) as u32,
                quality,
                fps,
                codec,
                ..Default::default()
            }],
        })
    }

    /// Why the last change was refused or could not be sent; empty when the
    /// last change went through.
    pub(crate) fn handle(&self) -> StreamControlHandle {
        self.handle.clone()
    }

    pub(crate) fn file_transfer(
        &self,
    ) -> std::sync::Arc<farwing_client_core::features::file_transfer::controller::Transport> {
        self.handle.file_transfer().clone()
    }

    pub fn error(&self) -> String {
        self.error
            .lock()
            .map(|error| error.clone())
            .unwrap_or_default()
    }

    fn clear_error(&self) {
        if let Ok(mut error) = self.error.lock() {
            error.clear();
        }
    }

    fn fail(&self, text: impl Into<String>) {
        if let Ok(mut error) = self.error.lock() {
            *error = text.into();
        }
    }

    /// Ask the host for `wanted`. Returns whether the shared handle took the
    /// request (false: the session is not ready, or the host refused it;
    /// [`Self::error`] says why).
    pub fn request(&self, wanted: farwing_protocol::session::StreamSettings) -> bool {
        let wanted = crate::prefs::sane(wanted);
        match self.handle.apply(control_settings(wanted)) {
            Ok(_) => {
                self.clear_error();
                true
            }
            Err(error) => {
                self.fail(format!("{error:#}"));
                false
            }
        }
    }
}

/// The picture this controller can actually take: its own screen, clamped to
/// what the decoder is opened for. The offer and the MediaCodec format both
/// use this, so the host never sends a size the decoder does not expect.
pub(crate) fn decode_geometry(display: (u32, u32)) -> (u32, u32) {
    (display.0.clamp(320, 3840), display.1.clamp(240, 2160))
}

/// Look up the selected pair only. A relay candidate gathered but never
/// used is not a relay route. ICE reports seconds, not milliseconds.
pub(crate) async fn selected_network(pc: &webrtc::peer_connection::RTCPeerConnection) -> String {
    use webrtc::{
        ice_transport::ice_candidate_type::RTCIceCandidateType::Relay, stats::StatsReportType,
    };
    let Some(pair) = pc
        .sctp()
        .transport()
        .ice_transport()
        .get_selected_candidate_pair()
        .await
    else {
        return "连接中\nRTT —".into();
    };
    let route = if pair.local.typ == Relay || pair.remote.typ == Relay {
        "TURN".to_owned()
    } else {
        format!("P2P · {}", pair.local.protocol.to_string().to_uppercase())
    };
    for item in pc.get_stats().await.reports.into_values() {
        if let StatsReportType::CandidatePair(stats) = item
            && stats.local_candidate_id == pair.local.stats_id
            && stats.remote_candidate_id == pair.remote.stats_id
            && stats.responses_received != 0
            && stats.current_round_trip_time.is_finite()
            && stats.current_round_trip_time >= 0.0
        {
            return format!(
                "{route}\nRTT {:.0} ms",
                stats.current_round_trip_time * 1000.0
            );
        }
    }
    format!("{route}\nRTT —")
}

/// What the shared controller offers for the settings the phone saved.
/// H.264 is the only codec this decoder takes; the frame rate is one of the
/// shared controller's levels (自动, or the level at or below the asked rate).
pub(crate) fn media_options(
    stream: farwing_protocol::session::StreamSettings,
) -> farwing_client_core::media::ConnectionMediaOptions {
    use farwing_client_core::media::{CodecPreference, ConnectionMediaOptions};
    ConnectionMediaOptions {
        frame_rate: frame_rate_choice(stream.fps),
        // None is the host's choice: it ranks the codecs both sides decode.
        codec: match stream.codec {
            None => CodecPreference::Auto,
            Some(farwing_protocol::session::Codec::H264) => CodecPreference::PreferH264,
            Some(farwing_protocol::session::Codec::Hevc) => CodecPreference::PreferH265,
            Some(farwing_protocol::session::Codec::Av1) => CodecPreference::PreferAv1,
        },
        quality: stream_quality(stream.quality),
        ..Default::default()
    }
}

/// The shared preferences the session starts under: the stream settings and
/// the per-device choices the phone's settings page edits.
#[allow(dead_code)]
pub(crate) fn control_preferences(
    stream: farwing_protocol::session::StreamSettings,
) -> StreamControlPreferences {
    control_preferences_with(stream, true, true)
}

pub(crate) fn control_preferences_with(
    stream: farwing_protocol::session::StreamSettings,
    clipboard_sync: bool,
    clipboard_files: bool,
) -> StreamControlPreferences {
    use farwing_client_core::features::viewing_settings::DevicePreferences;
    let mut preferences = StreamControlPreferences::from_saved(control_settings(stream));
    preferences.device = Some(DevicePreferences {
        codec: media_options(stream).codec.preferred().map(|c| match c {
            farwing_protocol::session::Codec::H264 => {
                farwing_client_core::media::CodecPreference::PreferH264
            }
            farwing_protocol::session::Codec::Hevc => {
                farwing_client_core::media::CodecPreference::PreferH265
            }
            farwing_protocol::session::Codec::Av1 => {
                farwing_client_core::media::CodecPreference::PreferAv1
            }
        }),
        clipboard_sync,
        clipboard_files,
        weak_network: match stream.weak_network {
            farwing_protocol::session::WeakNetwork::Bitrate => {
                farwing_client_core::features::viewing_settings::WeakNetwork::Bitrate
            }
            farwing_protocol::session::WeakNetwork::FrameRate => {
                farwing_client_core::features::viewing_settings::WeakNetwork::FrameRate
            }
        },
        cinema: stream.cinema,
        ..Default::default()
    });
    preferences
}

/// The saved settings as the shared controller's own type.
pub(crate) fn control_settings(
    stream: farwing_protocol::session::StreamSettings,
) -> StreamControlSettings {
    StreamControlSettings {
        hdr: stream.hdr,
        true_color: stream.chroma444,
        frame_rate: frame_rate_choice(stream.fps),
        quality: stream_quality(stream.quality),
        custom_bitrate_mbps: if stream.quality == farwing_protocol::session::Quality::Custom {
            (stream.bitrate_kbps / 1_000).max(1)
        } else {
            30
        },
    }
}

/// 自动 is 0; every other rate becomes the shared controller's level at or
/// below it.
pub(crate) fn frame_rate_choice(fps: u32) -> farwing_client_core::media::FrameRateChoice {
    use farwing_client_core::media::FrameRateChoice;
    if fps == 0 {
        FrameRateChoice::Auto
    } else if fps >= 144 {
        FrameRateChoice::Fps144
    } else if fps >= 90 {
        FrameRateChoice::Fps90
    } else if fps >= 60 {
        FrameRateChoice::Fps60
    } else {
        FrameRateChoice::Fps30
    }
}

/// The protocol's saved tier as the shared controller's name for it.
pub(crate) fn stream_quality(quality: farwing_protocol::session::Quality) -> StreamQuality {
    use farwing_protocol::session::Quality;
    match quality {
        Quality::Auto => StreamQuality::Auto,
        Quality::Low => StreamQuality::Fast,
        Quality::Standard => StreamQuality::Clear,
        Quality::High => StreamQuality::High,
        Quality::Ultra => StreamQuality::Original,
        Quality::Custom => StreamQuality::Custom,
        Quality::Lossless => StreamQuality::Lossless,
    }
}

/// The shared controller's tier as the protocol's wire quality.
fn wire_quality(quality: StreamQuality) -> crate::session::Quality {
    use crate::session::Quality;
    match quality {
        StreamQuality::Auto => Quality::Auto,
        StreamQuality::Fast => Quality::Low,
        StreamQuality::Clear => Quality::Standard,
        StreamQuality::High => Quality::High,
        StreamQuality::Original => Quality::Ultra,
        StreamQuality::Custom => Quality::Custom,
        StreamQuality::Lossless => Quality::Lossless,
    }
}

/// The shared settings as the wire `StreamSettings` the pages read.
fn stream_settings(
    settings: StreamControlSettings,
    display: farwing_client_core::media::LocalDisplayInfo,
    codec: i32,
) -> crate::session::StreamSettings {
    crate::session::StreamSettings {
        quality: wire_quality(settings.quality) as i32,
        bitrate_kbps: if settings.quality == StreamQuality::Custom {
            settings.custom_bitrate_mbps * 1_000
        } else {
            0
        },
        fps: settings
            .frame_rate
            .value(display)
            .min(display.refresh_hz.max(1))
            .max(1),
        chroma444: settings.true_color,
        hdr: settings.hdr,
        codec,
        cursor: true,
        weak_network: crate::session::WeakNetwork::Bitrate as i32,
        cinema: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_trust_is_shared_by_https_and_wss() -> Result<()> {
        let config = ServerConfig::new("demo.invalid:8443", None, Some(roots()))?;
        assert!(config.tls(true).is_ok());
        assert!(config.tls(false).is_ok());
        assert!(!config.accepts_endpoint(&"wss://another.invalid:8443/ws".parse()?));
        Ok(())
    }

    /// The saved stream maps onto the shared controller's settings without
    /// losing the tier or the automatic frame rate; a rate between the
    /// shared levels becomes the level at or below it.
    #[test]
    fn the_saved_stream_maps_onto_the_shared_settings() {
        let stream = crate::prefs::default_stream();
        let settings = control_settings(stream);
        assert_eq!(settings.quality, StreamQuality::Auto);
        assert_eq!(
            settings.frame_rate,
            farwing_client_core::media::FrameRateChoice::Fps60
        );
        assert_eq!(settings.custom_bitrate_mbps, 30);
        assert_eq!(
            frame_rate_choice(0),
            farwing_client_core::media::FrameRateChoice::Auto
        );
        assert_eq!(
            frame_rate_choice(30),
            farwing_client_core::media::FrameRateChoice::Fps30
        );
        assert_eq!(
            frame_rate_choice(75),
            farwing_client_core::media::FrameRateChoice::Fps60
        );
        assert_eq!(
            frame_rate_choice(120),
            farwing_client_core::media::FrameRateChoice::Fps90
        );
        assert_eq!(
            frame_rate_choice(240),
            farwing_client_core::media::FrameRateChoice::Fps144
        );
    }

    /// Every tier the phone can save comes back as the same wire quality.
    #[test]
    fn tiers_round_trip_through_the_shared_names() {
        use farwing_protocol::session::Quality;
        for quality in [
            Quality::Auto,
            Quality::Low,
            Quality::Standard,
            Quality::High,
            Quality::Ultra,
            Quality::Custom,
            Quality::Lossless,
        ] {
            let shared = stream_quality(quality);
            assert_eq!(wire_quality(shared).session(), quality);
        }
    }

    /// The offer asks for automatic quality and lets the host pick the codec
    /// at the phone's own screen; the H.264 decoder is always offered, opened
    /// for the clamped geometry.
    #[test]
    fn the_media_options_ask_for_automatic_quality_and_the_hosts_codec() {
        let options = media_options(crate::prefs::default_stream());
        assert_eq!(options.quality, StreamQuality::Auto);
        assert_eq!(
            options.codec,
            farwing_client_core::media::CodecPreference::Auto
        );
        let mut h264 = crate::prefs::default_stream();
        h264.codec = Some(farwing_protocol::session::Codec::H264);
        assert_eq!(
            media_options(h264).codec,
            farwing_client_core::media::CodecPreference::PreferH264
        );
        let mut hevc = crate::prefs::default_stream();
        hevc.codec = Some(farwing_protocol::session::Codec::Hevc);
        assert_eq!(
            media_options(hevc).codec,
            farwing_client_core::media::CodecPreference::PreferH265
        );
        let mut av1 = crate::prefs::default_stream();
        av1.codec = Some(farwing_protocol::session::Codec::Av1);
        assert_eq!(
            media_options(av1).codec,
            farwing_client_core::media::CodecPreference::PreferAv1
        );
        let display = (1080, 2400);
        let profile = options
            .resolve(farwing_client_core::media::LocalDisplayInfo {
                width: display.0,
                height: display.1,
                refresh_hz: 60,
            })
            .unwrap();
        let support = rtc::media_support(profile, false).unwrap();
        let decoder = support.decoders.first().expect("a decoder is offered");
        assert!(!decoder.chroma444 && !decoder.bit10);
        assert_eq!((decoder.width, decoder.height), (1080, 2160));
    }

    /// The host caps its own encoder by the offer, so the claim has to be the
    /// picture MediaCodec is opened for: the panel, clamped to the largest
    /// size the decoder is given.
    #[test]
    fn the_offered_decoder_is_the_picture_the_decoder_opens() {
        use farwing_protocol::session::Codec;
        for display in [(1920, 1080), (1280, 720), (3840, 2160), (7680, 4320)] {
            let options = media_options(crate::prefs::default_stream());
            let profile = options
                .resolve(farwing_client_core::media::LocalDisplayInfo {
                    width: display.0,
                    height: display.1,
                    refresh_hz: 60,
                })
                .unwrap();
            let support = rtc::media_support(profile, false).unwrap();
            let decoder = support.decoders.first().expect("a decoder is offered");
            assert_eq!(decoder.codec, Codec::H264);
            assert_eq!(
                (decoder.width, decoder.height),
                decode_geometry(display),
                "the host must not be told a size the decoder will not open"
            );
            assert!(decoder.width <= 3840 && decoder.height <= 2160);
        }
        assert_eq!(decode_geometry((7680, 4320)), (3840, 2160));
        assert_eq!(decode_geometry((100, 100)), (320, 240));
    }
}
