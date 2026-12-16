//! Android Keystore identity and UI projection of the shared account/session APIs.
use crate::session::{self, ReceiverStats};
use crate::{control::ControlChannel, ui::devices::DeviceRow, video_output};
use anyhow::{Context, Result, bail, ensure};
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

pub struct ControllerSessionInfo {
    pub video: Option<video_output::Receiver>,
    /// This controller's receive counters, so the UI can report the frames it
    /// actually shows.
    pub counters: std::sync::Arc<ReceiverCounters>,
    /// What the host reports it holds and sends, as it changes.
    pub transport: std::sync::Arc<TransportChannel>,
    /// The control token and the input frames it unlocks.
    pub control: Option<std::sync::Arc<ControlChannel>>,
}

/// The stream as the host reports it, and the way to ask for another.
///
/// A change made while watching is a `SESSION` `StreamRequest` over the
/// session data channel: the transfer stays up, the host re-encodes, and the
/// next `StreamState` says what the picture became.
#[derive(Default)]
pub struct TransportChannel {
    /// The last state the host sent.
    state: std::sync::Mutex<Option<crate::session::StreamState>>,
    /// What the host holds of this controller's request, in the protocol's
    /// own type so it can be compared with a saved setting.
    held: std::sync::Mutex<Option<farwing_protocol::session::StreamSettings>>,
    /// Requests to send, handed to the session task.
    outgoing: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>>,
    /// Why the last change failed, in the interface language.
    error: std::sync::Mutex<String>,
    /// The sequence of the last request put on the wire.
    sequence: std::sync::atomic::AtomicI64,
}

impl TransportChannel {
    /// What the host last reported: its revision, the tier and rate in effect,
    /// and what it can send at most.
    pub fn state(&self) -> Option<crate::session::StreamState> {
        self.state.lock().ok().and_then(|state| state.clone())
    }

    /// The stream the host holds of this controller's request.
    pub fn held(&self) -> Option<farwing_protocol::session::StreamSettings> {
        *self.held.lock().ok()?
    }

    /// Why the last change was refused or could not be sent; empty when the
    /// last change went through.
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

    /// Ask the host for `wanted`. Returns whether the request reached the
    /// session (false: the data channels are not open yet, or have closed).
    pub fn request(&self, wanted: farwing_protocol::session::StreamSettings) -> bool {
        // 自动 is stored as 0 frames per second; the host has no such value, so
        // it goes out as the protocol's maximum and the host clamps it to the
        // display it encodes.
        let wanted = crate::prefs::for_host(wanted);
        let held = self
            .held()
            .map(crate::session::StreamSettings::from)
            .unwrap_or_else(
                || crate::session::StreamSettings::from(crate::prefs::default_stream()),
            );
        let request = crate::session::StreamRequest::between(
            held,
            crate::session::StreamSettings::from(wanted),
        );
        if request.is_empty() {
            self.clear_error();
            return true;
        }
        let Ok(outgoing) = self.outgoing.lock() else {
            return false;
        };
        let Some(outgoing) = outgoing.as_ref() else {
            return false;
        };
        // Even IDs for stream requests, odd for control turns on the same channel.
        let sequence = self
            .sequence
            .fetch_add(2, std::sync::atomic::Ordering::Relaxed)
            + 2;
        let frame = crate::session::request(
            sequence,
            crate::session::SessionBody::StreamRequest(request),
        );
        if outgoing.send(frame).is_err() {
            self.fail("会话已断开，画质修改没有发送。");
            return false;
        }
        self.clear_error();
        true
    }

    /// Take the `StreamState` the host pushed, and note what it now holds.
    fn absorb(&self, state: crate::session::StreamState) {
        if let Ok(mut current) = self.state.lock()
            && current
                .as_ref()
                .is_none_or(|old| state.revision >= old.revision)
        {
            if let Some(settings) = state.settings
                && let Ok(mut held) = self.held.lock()
            {
                *held = Some(settings.into());
            }
            *current = Some(state);
        }
    }

    /// Answer to request `sequence`: refused when `error` is set.
    fn settled(&self, error: Option<farwing_protocol::peer::PeerError>) {
        match error {
            Some(error) => self.fail(crate::session::refusal_text(&error)),
            None => self.clear_error(),
        }
    }

    /// Even requests change the stream; pushes carry request ID zero.
    fn absorb_frame(&self, received: session::Received) {
        if let Some(error) = received.error {
            self.settled(Some(error));
            return;
        }
        if let Some(crate::session::SessionBody::Stream(state)) = received.body {
            self.absorb(state);
        }
        if received.request_id != 0 {
            self.settled(None);
        }
    }
}

/// The picture this controller can actually take: its own screen, clamped to
/// what the decoder is opened for. The offer and the MediaCodec format both
/// use this, so the host never sends a size the decoder does not expect.
pub(crate) fn decode_geometry(display: (u32, u32)) -> (u32, u32) {
    (display.0.clamp(320, 3840), display.1.clamp(240, 2160))
}

/// What this controller offers at `session.start`.
///
/// The host intersects these with its own encoders, so the picture a phone
/// gets is the largest both sides take. Asking for 640x360 (as this used to)
/// pinned every session to the smallest tier whatever the host could send,
/// because the host only encodes what it was asked for.
fn offer_options(
    display: (u32, u32),
    stream: farwing_protocol::session::StreamSettings,
) -> farwing_protocol::session::ConnectOptions {
    use farwing_protocol::session::{Codec, ConnectOptions, Decoder, LocalDisplay, StreamSettings};
    // MediaCodec decodes H.264 High in 4:2:0 8-bit, and it is opened for the
    // screen: claiming more than that invites a tier this decoder cannot take,
    // and a 4K *format* on this emulator decodes nothing at all.
    let (width, height) = decode_geometry(display);
    let decoders = vec![Decoder {
        codec: Codec::H264,
        chroma444: false,
        bit10: false,
        width,
        height,
        hardware: true,
        av1_visible_size: false,
    }];
    ConnectOptions {
        decoders,
        display: Some(LocalDisplay {
            width: display.0,
            height: display.1,
            scale: 0,
        }),
        // The user's saved transport, with the one field this decoder owns: it
        // takes H.264 only. 自动 (stored as 0 frames per second) goes out as the
        // protocol's maximum, which the host clamps to the display it encodes.
        stream: Some(StreamSettings {
            codec: Some(Codec::H264),
            ..crate::prefs::for_host(stream)
        }),
        e2ee_only: false,
    }
}
/// Look up the selected pair only. A relay candidate gathered but never
/// used is not a relay route. ICE reports seconds, not milliseconds.
async fn selected_network(pc: &webrtc::peer_connection::RTCPeerConnection) -> String {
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

impl ReceiverCounters {
    /// One second's rates, or `None` when nothing arrived (the host ignores a
    /// zero receive rate, so a stalled stream reports nothing rather than a
    /// fake one).
    pub(crate) fn snapshot(&self) -> Option<ReceiverStats> {
        use std::sync::atomic::Ordering;
        let received = self.received.swap(0, Ordering::Relaxed);
        let decoded = self.decoded.swap(0, Ordering::Relaxed);
        let rendered = self.rendered.swap(0, Ordering::Relaxed);
        let micros = self.decode_micros.swap(0, Ordering::Relaxed);
        let dropped = self.dropped.swap(0, Ordering::Relaxed);
        if received == 0 {
            return None;
        }
        Some(ReceiverStats {
            receive_fps: received as f32,
            decode_fps: decoded as f32,
            render_fps: rendered as f32,
            decode_delay_ms: if decoded == 0 {
                0.0
            } else {
                micros as f32 / decoded as f32 / 1000.0
            },
            dropped_frames: dropped,
        })
    }
}

/// `SESSION` `ReceiverStats`, verbatim the wire shape the desktop sends.
fn receiver_stats_frame(stats: &ReceiverStats) -> Vec<u8> {
    session::push(session::SessionBody::ReceiverStats(stats.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_reports_do_not_change_the_stream_diff_baseline() {
        let transport = TransportChannel::default();
        for (revision, fps) in [(3, 60), (2, 24)] {
            let state = session::StreamState {
                revision,
                settings: Some(session::StreamSettings {
                    fps,
                    ..Default::default()
                }),
                ..Default::default()
            };
            transport.absorb(state);
        }
        assert_eq!(transport.state().unwrap().revision, 3);
        assert_eq!(transport.held().unwrap().fps, 60);
    }

    #[test]
    fn server_trust_is_shared_by_https_and_wss() -> Result<()> {
        let config = ServerConfig::new("demo.invalid:8443", None, Some(roots()))?;
        assert!(config.tls(true).is_ok());
        assert!(config.tls(false).is_ok());
        assert!(!config.accepts_endpoint(&"wss://another.invalid:8443/ws".parse()?));
        Ok(())
    }

    /// The offer decides everything the host sends: a pinned 640x360 at a
    /// fixed bitrate is what kept this controller at the smallest tier, and a
    /// decoder claim larger than the panel invites a tier that will not decode.
    #[test]
    fn the_offer_asks_for_automatic_quality_at_the_real_screen() {
        let display = (1080, 2400);
        let offer = offer_options(display, crate::prefs::default_stream());
        let stream = offer.stream.expect("the offer states its stream");
        assert_eq!(
            stream.quality,
            farwing_protocol::session::Quality::Auto,
            "the default asks for automatic quality, not a pinned tier"
        );
        assert_eq!(
            stream.bitrate_kbps, 0,
            "automatic quality carries no fixed rate"
        );
        let stated = offer.display.expect("the offer states its display");
        assert_eq!((stated.width, stated.height), display);
        let decoder = offer.decoders.first().expect("a decoder is offered");
        assert_eq!(
            (decoder.width, decoder.height),
            decode_geometry(display),
            "the host encodes what the decoder is opened for, no more"
        );
        assert_eq!(
            (decoder.width, decoder.height),
            (1080, 2160),
            "a tall phone is clamped to the tallest picture the decoder takes"
        );
    }

    /// The host caps its own encoder by the offer, so the claim has to be the
    /// picture MediaCodec is opened for: the panel, clamped to the largest
    /// size the decoder is given.
    #[test]
    fn the_offered_decoder_is_the_picture_the_decoder_opens() {
        for display in [(1920, 1080), (1280, 720), (3840, 2160), (7680, 4320)] {
            let offer = offer_options(display, crate::prefs::default_stream());
            let decoder = offer.decoders.first().expect("a decoder is offered");
            assert!(decoder.hardware, "MediaCodec is the hardware path");
            assert!(!decoder.chroma444 && !decoder.bit10);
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

    /// A `SESSION` push of `ReceiverStats`: the host reads the five fields
    /// back and the frame is the one it expects.
    #[test]
    fn receiver_stats_encode_as_the_session_message_the_host_reads() {
        let frame = receiver_stats_frame(&ReceiverStats {
            receive_fps: 30.0,
            decode_fps: 28.0,
            render_fps: 28.0,
            decode_delay_ms: 12.5,
            dropped_frames: 3,
        });
        let (header, body) = farwing_protocol::peer::decode(&frame).expect("a peer frame");
        assert_eq!(
            header.frame_type(),
            Some(farwing_protocol::peer::FrameType::Session)
        );
        assert_eq!(header.request_id, 0, "a push carries no request id");
        assert!(!header.is_response());

        // Field 7 is `ReceiverStats`; walk the protobuf by hand, as the host's
        // prost decoder would.
        let mut at = 0;
        let (field, _) = varint(&body, &mut at);
        assert_eq!(field >> 3, 7, "the oneof tag is ReceiverStats");
        let (length, _) = varint(&body, &mut at);
        let stats = &body[at..at + length as usize];
        let mut at = 0;
        let mut floats = Vec::new();
        let mut dropped = 0;
        while at < stats.len() {
            let (key, _) = varint(stats, &mut at);
            match (key >> 3, key & 7) {
                (field @ 1..=4, 5) => {
                    let bytes: [u8; 4] = stats[at..at + 4].try_into().unwrap();
                    at += 4;
                    floats.push((field, f32::from_bits(u32::from_le_bytes(bytes))));
                }
                (5, 0) => {
                    let (value, _) = varint(stats, &mut at);
                    dropped = value;
                }
                (field, wire) => panic!("unexpected field {field} of wire type {wire}"),
            }
        }
        assert_eq!(floats, [(1, 30.0), (2, 28.0), (3, 28.0), (4, 12.5),]);
        assert_eq!(dropped, 3);
    }

    /// A protobuf varint, positioned at `at`.
    fn varint(bytes: &[u8], at: &mut usize) -> (u64, usize) {
        let mut value = 0u64;
        let mut shift = 0;
        let start = *at;
        loop {
            let byte = bytes[*at];
            *at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        (value, *at - start)
    }
}
