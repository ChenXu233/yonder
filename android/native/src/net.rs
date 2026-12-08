//! Minimal Phase 1 account path for the Android controller.
//!
//! It speaks the same signed HTTPS control plane as the desktop client, but
//! keeps only what login and device listing need. The device key is stored in
//! the app's private files directory; Keystore wrapping comes with the Phase 1
//! secure-storage follow-up.

use crate::ui::devices::DeviceRow;
use anyhow::{Context, Result, bail};
use farwing_protocol::crypto::{self, DeviceKey};
use farwing_protocol::{Platform, api};
use reqwest::{
    Client, Method,
    header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
    keyring::Entry::new("cool.cnb.farwing", "device-key").context("open Android Keystore entry")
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

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn normalize_server(server: &str) -> Result<String> {
    let server = server.trim().trim_end_matches('/');
    if server.is_empty() {
        bail!("服务器地址为空");
    }
    if server.starts_with("http://") {
        bail!("Android 客户端只接受 HTTPS 服务器地址");
    }
    Ok(if server.starts_with("https://") {
        server.to_owned()
    } else {
        format!("https://{server}")
    })
}

fn url(base: &str, path: &str) -> String {
    format!("{base}{path}")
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

fn signed_headers(
    identity: &SavedIdentity,
    key: &DeviceKey,
    method: &str,
    path: &str,
    body: &[u8],
    bearer: Option<&str>,
) -> Result<HeaderMap> {
    let timestamp = now_ms();
    let signature = key.sign(&crypto::request_message(method, path, timestamp, body));
    let mut headers = base_headers();
    headers.insert(
        HeaderName::from_static(farwing_protocol::headers::DEVICE_ID),
        HeaderValue::from_str(&identity.device_id).context("invalid device id header")?,
    );
    headers.insert(
        HeaderName::from_static(farwing_protocol::headers::TIMESTAMP),
        HeaderValue::from(timestamp),
    );
    headers.insert(
        HeaderName::from_static(farwing_protocol::headers::SIGNATURE),
        HeaderValue::from_str(&signature).context("invalid signature header")?,
    );
    if let Some(token) = bearer {
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).context("invalid bearer token")?,
        );
    }
    Ok(headers)
}

async fn send<T: serde::de::DeserializeOwned>(
    client: &Client,
    method: Method,
    url: &str,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
) -> Result<T> {
    let mut request = client.request(method, url).headers(headers);
    if let Some(body) = body {
        request = request
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
    }
    let response = request.send().await.context("HTTPS request")?;
    let status = response.status();
    let bytes = response.bytes().await.context("HTTPS response")?;
    if !status.is_success() {
        let text = String::from_utf8_lossy(&bytes);
        bail!("HTTP {}: {}", status.as_u16(), text);
    }
    serde_json::from_slice(&bytes).context("decode server response")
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

fn device_row(device: api::Device, current: bool, shared: bool) -> DeviceRow {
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
        version: device.version,
        owner: device
            .owner
            .map(|owner| owner.display_name().to_owned())
            .unwrap_or_default(),
    }
}

fn device_rows(list: api::DeviceList) -> Vec<DeviceRow> {
    let mut rows = vec![device_row(list.current_device, true, false)];
    rows.extend(list.own.into_iter().map(|d| device_row(d, false, false)));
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
    let base = normalize_server(server)?;
    if username.trim().is_empty() {
        bail!("用户名为空");
    }
    if password.is_empty() {
        bail!("密码为空");
    }

    let mut identity = SavedIdentity::load_or_create(data_dir.as_deref())?;
    let key = identity.key()?;
    let builder = Client::builder().user_agent(concat!(
        "Farwing/",
        env!("CARGO_PKG_VERSION"),
        " (android; controller)"
    ));
    #[cfg(feature = "local-test-tls")]
    // Only for the loopback emulator server with its generated self-signed
    // certificate. Never enable this feature for a release APK.
    let builder = builder.danger_accept_invalid_certs(true);
    let client = builder.build().context("build HTTPS client")?;

    let registration_stale = identity.device_id.is_empty() || identity.server != base;
    if registration_stale {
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
        let response: api::DeviceInitResponse = send(
            &client,
            Method::POST,
            &url(&base, api::path::DEVICE_INIT),
            base_headers(),
            Some(body),
        )
        .await
        .context("register Android device")?;

        identity.device_id = response.device_id;
        identity.server = base.clone();
        if let Some(dir) = &data_dir {
            save_identity(&dir.join("identity.json"), &identity)?;
        }
    }

    let request = api::LoginRequest {
        username: username.trim().to_owned(),
        password: password.to_owned(),
    };
    let body = serde_json::to_vec(&request).context("encode login")?;
    let login: api::LoginResponse = send(
        &client,
        Method::POST,
        &url(&base, api::path::LOGIN),
        signed_headers(&identity, &key, "POST", api::path::LOGIN, &body, None)?,
        Some(body),
    )
    .await
    .context("sign in")?;

    let access_token = login.access_token;
    let devices = fetch_devices(&client, &base, &identity, &key, &access_token).await?;

    Ok(LoginResult {
        devices,
        server: base,
        access_token,
    })
}

async fn fetch_devices(
    client: &Client,
    base: &str,
    identity: &SavedIdentity,
    key: &DeviceKey,
    token: &str,
) -> Result<Vec<DeviceRow>> {
    let list: api::DeviceList = send(
        client,
        Method::GET,
        &url(base, api::path::DEVICES),
        signed_headers(identity, key, "GET", api::path::DEVICES, &[], Some(token))?,
        None,
    )
    .await
    .context("list devices")?;
    Ok(device_rows(list))
}

#[derive(Clone, Debug)]
pub struct CreatedSession {
    pub session_id: String,
    pub target_alias: String,
    pub endpoints: Vec<String>,
    ticket: String,
}

/// Ask the server to open a controller session to `target_device_id`.
///
/// The returned endpoints are the realtime admission endpoints for the
/// controller connection. Media is not started here yet.
pub async fn create_session(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    target_device_id: &str,
) -> Result<CreatedSession> {
    let base = normalize_server(server)?;
    let identity = SavedIdentity::load_or_create(data_dir.as_deref())?;
    if identity.device_id.is_empty() {
        bail!("设备尚未注册");
    }
    let key = identity.key()?;
    let client = local_client()?;
    let request = api::CreateSessionRequest {
        target_device_id: target_device_id.to_owned(),
        purpose: api::Purpose::Desktop,
        presence: false,
        visit: String::new(),
    };
    let body = serde_json::to_vec(&request).context("encode session request")?;
    let ticket: api::SessionTicket = send(
        &client,
        Method::POST,
        &url(&base, api::path::SESSIONS),
        signed_headers(
            &identity,
            &key,
            "POST",
            api::path::SESSIONS,
            &body,
            Some(token),
        )?,
        Some(body),
    )
    .await
    .context("create controller session")?;
    Ok(CreatedSession {
        session_id: ticket.session_id,
        target_alias: ticket.target.alias,
        endpoints: ticket.endpoints,
        ticket: ticket.ticket,
    })
}

/// Refresh the device list with the login token. Used while presence keeps the
/// current device online so its row does not stay at the login-time snapshot.
pub async fn list_devices(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
) -> Result<Vec<DeviceRow>> {
    let base = normalize_server(server)?;
    let identity = SavedIdentity::load_or_create(data_dir.as_deref())?;
    if identity.device_id.is_empty() {
        bail!("设备尚未注册");
    }
    let key = identity.key()?;
    let client = local_client()?;
    fetch_devices(&client, &base, &identity, &key, token).await
}

// ------------------------------------------------------------------ presence

use futures_util::{SinkExt, StreamExt};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::net::TcpStream;

async fn presence_ticket(
    server: &str,
    token: &str,
    data_dir: Option<&Path>,
) -> Result<api::PresenceTicket> {
    let identity = SavedIdentity::load_or_create(data_dir)?;
    if identity.device_id.is_empty() {
        bail!("设备尚未注册");
    }
    let key = identity.key()?;
    let client = local_client()?;
    send(
        &client,
        Method::POST,
        &url(server, api::path::PRESENCE_TICKET),
        signed_headers(
            &identity,
            &key,
            "POST",
            api::path::PRESENCE_TICKET,
            &[],
            Some(token),
        )?,
        None,
    )
    .await
    .context("request presence ticket")
}

fn local_client() -> Result<Client> {
    let builder = Client::builder().user_agent(concat!(
        "Farwing/",
        env!("CARGO_PKG_VERSION"),
        " (android; controller)"
    ));
    #[cfg(feature = "local-test-tls")]
    let builder = builder.danger_accept_invalid_certs(true);
    builder.build().context("build HTTPS client")
}

#[allow(deprecated)]
fn tls_config() -> Result<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();

    #[cfg(feature = "local-test-tls")]
    {
        return Ok(rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify(
                rustls::crypto::ring::default_provider().into(),
            )))
            .with_no_client_auth());
    }

    #[cfg(not(feature = "local-test-tls"))]
    {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Ok(rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth())
    }
}

#[cfg(feature = "local-test-tls")]
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

#[cfg(feature = "local-test-tls")]
impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _leaf: &rustls::pki_types::CertificateDer<'_>,
        _chain: &[rustls::pki_types::CertificateDer<'_>],
        _name: &rustls::pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            signed,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signed,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

async fn connect_presence(endpoint: &str, ticket: &str, online: &AtomicBool) -> Result<()> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let mut request = endpoint
        .into_client_request()
        .context("build presence WebSocket request")?;
    let headers = request.headers_mut();
    headers.insert(
        tokio_tungstenite::tungstenite::http::HeaderName::from_static(
            farwing_protocol::headers::PROTOCOL,
        ),
        tokio_tungstenite::tungstenite::http::HeaderValue::from(farwing_protocol::PROTOCOL_VERSION),
    );
    headers.insert(
        tokio_tungstenite::tungstenite::http::HeaderName::from_static(
            farwing_protocol::headers::TICKET,
        ),
        tokio_tungstenite::tungstenite::http::HeaderValue::from_str(ticket)
            .context("invalid presence ticket")?,
    );

    let uri = request.uri().clone();
    let host = uri.host().context("presence URL has no host")?.to_owned();
    let port = uri.port_u16().unwrap_or(443);
    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .context("connect presence TCP")?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config()?));
    let name = rustls::pki_types::ServerName::try_from(host).context("presence TLS server name")?;
    let tls = connector
        .connect(name, tcp)
        .await
        .context("presence TLS handshake")?;
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(farwing_protocol::limits::MAX_WS_FRAME * 2))
        .max_frame_size(Some(farwing_protocol::limits::MAX_WS_FRAME * 2));
    let (socket, _) = tokio_tungstenite::client_async_with_config(request, tls, Some(config))
        .await
        .context("presence WebSocket handshake")?;

    let (mut sink, mut reader) = socket.split();
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(20));
    let mut opened = false;
    online.store(false, Ordering::Relaxed);

    loop {
        tokio::select! {
            message = reader.next() => {
                let Some(message) = message else {
                    return Ok(());
                };
                let message = message.context("read presence frame")?;
                match message {
                    tokio_tungstenite::tungstenite::Message::Close(_) => return Ok(()),
                    tokio_tungstenite::tungstenite::Message::Ping(payload) => {
                        sink.send(tokio_tungstenite::tungstenite::Message::Pong(payload)).await?;
                    }
                    tokio_tungstenite::tungstenite::Message::Text(text) => {
                        let Ok(envelope) = farwing_protocol::realtime::Envelope::decode(&text) else {
                            continue;
                        };
                        if envelope.v != farwing_protocol::PROTOCOL_VERSION {
                            continue;
                        }
                        match envelope.kind.as_str() {
                            farwing_protocol::realtime::types::HELLO => {
                                if let Ok(hello) = envelope.body::<farwing_protocol::realtime::Hello>() {
                                    opened = true;
                                    online.store(true, Ordering::Relaxed);
                                    heartbeat = tokio::time::interval(
                                        std::time::Duration::from_millis(u64::from(hello.heartbeat_ms).max(5_000)),
                                    );
                                }
                            }
                            farwing_protocol::realtime::types::PING => {
                                let pong = farwing_protocol::realtime::Envelope {
                                    kind: farwing_protocol::realtime::types::PONG.to_owned(),
                                    ..envelope
                                };
                                sink.send(tokio_tungstenite::tungstenite::Message::Text(pong.encode().into())).await?;
                            }
                            farwing_protocol::realtime::types::PONG => {}
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick(), if opened => {
                let ping = farwing_protocol::realtime::Envelope::new(
                    farwing_protocol::realtime::types::PING,
                    farwing_protocol::realtime::Ping { t: now_ms() },
                );
                sink.send(tokio_tungstenite::tungstenite::Message::Text(ping.encode().into())).await
                    .context("send presence heartbeat")?;
            }
        }
    }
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
        let ticket = match presence_ticket(&server, &token, data_dir.as_deref()).await {
            Ok(ticket) => ticket,
            Err(error) => {
                log::warn!("presence ticket failed: {error:#}");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
        };
        let retry = std::time::Duration::from_millis(u64::from(ticket.retry_delay_ms).max(1_000));
        let mut connected = false;
        for endpoint in ticket
            .endpoints
            .iter()
            .filter(|endpoint| !endpoint.is_empty())
        {
            match connect_presence(endpoint, &ticket.ticket, &online).await {
                Ok(()) => {
                    connected = true;
                }
                Err(error) => log::warn!("presence connect {endpoint} failed: {error:#}"),
            }
            if connected {
                break;
            }
        }
        online.store(false, Ordering::Relaxed);
        tokio::time::sleep(retry).await;
    }
}

// ------------------------------------------------------- controller session

/// What this controller's receive path is doing, once a second, to the host
/// (`SESSION` `ReceiverStats`). The host caps the frame rate of every stream
/// while this controller's decoder falls behind, so a phone that cannot keep up
/// gets fewer frames instead of a growing backlog.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReceiverStats {
    pub receive_fps: f32,
    pub decode_fps: f32,
    pub render_fps: f32,
    pub decode_delay_ms: f32,
    pub dropped_frames: u32,
}

/// Counters the receiving side updates; the reporter reads them.
#[derive(Default)]
pub struct ReceiverCounters {
    received: std::sync::atomic::AtomicU32,
    decoded: std::sync::atomic::AtomicU32,
    rendered: std::sync::atomic::AtomicU32,
    dropped: std::sync::atomic::AtomicU32,
    decode_micros: std::sync::atomic::AtomicU64,
}

impl ReceiverCounters {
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

pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub struct ControllerSessionInfo {
    pub session_id: String,
    pub host_device_id: String,
    pub host_public_key: String,
    pub target_alias: String,
    pub grants: Vec<String>,
    pub attempt_id: String,
    pub video: Option<std::sync::mpsc::Receiver<VideoFrame>>,
    /// This controller's receive counters, so the UI can report the frames it
    /// actually shows.
    pub counters: std::sync::Arc<ReceiverCounters>,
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
fn offer_options(display: (u32, u32)) -> farwing_protocol::session::ConnectOptions {
    use farwing_protocol::session::{
        Codec, ConnectOptions, Decoder, LocalDisplay, Quality, StreamSettings, WeakNetwork,
    };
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
        stream: Some(StreamSettings {
            // Automatic: the host picks the tier the link supports and
            // re-decides as its estimate moves. A fixed custom bitrate is
            // what pinned this controller at 500 kbps before.
            quality: Quality::Auto,
            bitrate_kbps: 0,
            fps: 60,
            codec: Some(Codec::H264),
            cursor: true,
            // Shed frames before pixels when the link cannot keep up: a
            // sharper picture at a lower rate reads better on a phone than a
            // stuttering one.
            weak_network: WeakNetwork::FrameRate,
            ..Default::default()
        }),
        e2ee_only: false,
    }
}

/// The media description both ends agree on: the shared RTP wire tables, so
/// payload types, RTX/RS-FEC streams and header extension IDs match the host's.
fn media_engine() -> Result<(
    webrtc::api::media_engine::MediaEngine,
    webrtc::interceptor::registry::Registry,
)> {
    use webrtc::api::media_engine::MediaEngine;
    use webrtc::interceptor::registry::Registry;
    use webrtc::interceptor::report::receiver::ReceiverReport;
    use webrtc::interceptor::twcc::receiver::Receiver as TransportFeedbackReceiver;

    let mut media = MediaEngine::default();
    farwing_rtc_wire::register_codecs(&mut media).context("register codecs")?;
    farwing_rtc_wire::register_header_extensions(&mut media, &[]).context("register extensions")?;

    let mut registry = Registry::new();
    registry.add(Box::new(
        ReceiverReport::builder().with_jittered_media_intervals(
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(5),
        ),
    ));
    // The host's sender-side congestion controller needs a transport-wide
    // feedback stream that is dense enough to steer it: at 25 ms it can react
    // within one interval, which is what keeps a 1080p stream from backing up.
    let registry = webrtc::api::interceptor_registry::configure_twcc_receiver_with_builder(
        registry,
        &mut media,
        TransportFeedbackReceiver::builder().with_interval(std::time::Duration::from_millis(25)),
    )
    .context("register transport feedback")?;
    Ok((media, registry))
}

/// The transport settings the desktop client uses.
fn setting_engine() -> webrtc::api::setting_engine::SettingEngine {
    use webrtc::api::setting_engine::{SctpMaxMessageSize, SettingEngine};
    let mut settings = SettingEngine::default();
    settings.set_sctp_max_message_size_can_send(SctpMaxMessageSize::Bounded(
        farwing_rtc_wire::MAX_DATA_CHANNEL_MESSAGE_SIZE,
    ));
    settings
        .set_data_channel_receive_limit(farwing_rtc_wire::MAX_DATA_CHANNEL_MESSAGE_SIZE as usize);
    // webrtc-rs reads each datagram into a 1460-byte buffer by default and
    // silently drops longer ones; a 1500-byte path carries up to 1472 bytes of
    // UDP payload, so every full-size host packet would be discarded. This is
    // what broke sessions above 360p: the higher the bitrate, the more of the
    // stream is full-size packets.
    settings.set_receive_mtu(2048);
    // Loss recovery reorders: a repair arrives after later packets, and a
    // 64-packet replay window rejects it as a replay.
    settings.set_srtp_replay_protection_window(1024);
    settings.set_srtcp_replay_protection_window(128);
    settings.set_continual_gathering(true);
    settings
}

/// What this controller can do, as the peer `HELLO` declares it. The host
/// decides how it sends video from these: `video.recovery` makes it offer
/// long-term references instead of keyframes for every loss, and a controller
/// that declares nothing is treated as one that cannot recover at all.
fn controller_features() -> std::collections::BTreeMap<String, u32> {
    use farwing_protocol::peer::feature;
    [
        // Recovery frames rather than full keyframes on every loss.
        (feature::VIDEO_RECOVERY, 1),
        // The cursor is drawn into the picture (`stream.cursor` above).
        (feature::CURSOR_PARTICIPANTS, 1),
    ]
    .into_iter()
    .map(|(name, level)| (name.to_owned(), level))
    .collect()
}

/// Connect the controller WebSocket, complete `session.start`, and send
/// the first signed WebRTC offer.
async fn controller_session(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    target_device_id: &str,
    display: (u32, u32),
) -> Result<(
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>,
    ControllerSessionInfo,
    std::sync::Arc<webrtc::peer_connection::RTCPeerConnection>,
    tokio::sync::mpsc::UnboundedReceiver<webrtc::ice_transport::ice_candidate::RTCIceCandidateInit>,
    Vec<std::sync::Arc<webrtc::data_channel::RTCDataChannel>>,
    std::sync::mpsc::Sender<DecodeCommand>,
    std::sync::mpsc::Receiver<VideoFrame>,
)> {
    use farwing_protocol::realtime::{Envelope, SessionStart, types};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use webrtc::api::APIBuilder;
    use webrtc::ice_transport::ice_server::RTCIceServer;
    use webrtc::peer_connection::configuration::RTCConfiguration;
    use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
    use webrtc::rtp_transceiver::rtp_codec::RTPCodecType;
    use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;

    let created = create_session(server, token, data_dir.clone(), target_device_id).await?;
    let endpoint = created
        .endpoints
        .iter()
        .find(|endpoint| !endpoint.is_empty())
        .context("session ticket has no realtime endpoint")?;
    let mut socket = open_controller_socket(endpoint, &created.ticket).await?;

    let attempt_id = uuid::Uuid::new_v4().to_string();
    let request_id = format!("c-{}", uuid::Uuid::new_v4());
    let start = SessionStart {
        attempt_id: attempt_id.clone(),
        options: offer_options(display),
        purpose: None,
        visit: String::new(),
    };
    let envelope = Envelope::new(types::SESSION_START, start).with_id(request_id.clone());
    socket
        .send(Message::Text(envelope.encode().into()))
        .await
        .context("send session.start")?;

    let started = loop {
        let message = socket
            .next()
            .await
            .context("controller WebSocket ended before session.start ack")??;
        let Message::Text(text) = message else {
            continue;
        };
        let envelope = Envelope::decode(&text).context("decode controller realtime frame")?;
        if envelope.re.as_deref() != Some(request_id.as_str()) {
            continue;
        }
        if envelope.kind == types::ERROR {
            let error: farwing_protocol::ErrorBody =
                envelope.body().context("decode session.start error")?;
            bail!("创建会话失败：{}", error.message);
        }
        break envelope
            .body::<farwing_protocol::realtime::SessionStarted>()
            .context("decode session.started")?;
    };

    let identity = SavedIdentity::load_or_create(data_dir.as_deref())?;
    let key = identity.key()?;

    let (media, registry) = media_engine()?;
    let api = APIBuilder::new()
        .with_media_engine(media)
        .with_interceptor_registry(registry)
        .with_setting_engine(setting_engine())
        .build();
    let pc = std::sync::Arc::new(
        api.new_peer_connection(RTCConfiguration {
            ice_servers: started
                .ice_servers
                .iter()
                .map(|server| RTCIceServer {
                    urls: server.urls.clone(),
                    username: server.username.clone(),
                    credential: server.credential.clone(),
                })
                .collect(),
            ..Default::default()
        })
        .await
        .context("create WebRTC peer connection")?,
    );

    let transceiver = || RTCRtpTransceiverInit {
        direction: RTCRtpTransceiverDirection::Recvonly,
        send_encodings: Vec::new(),
    };
    for index in 0..5 {
        pc.add_transceiver_from_kind(RTPCodecType::Video, Some(transceiver()))
            .await
            .with_context(|| format!("add receive video transceiver {index}"))?;
    }
    // No audio transceiver: nothing plays audio yet, and the host sends every
    // negotiated stream. Audio packets whose SSRC owns no track never reach an
    // interceptor, so the transport feedback counts half the link as lost and
    // goog_cc pins the session to its minimum bitrate. Negotiate audio when
    // something can play it.

    let mut data_channels = Vec::new();
    for label in farwing_protocol::peer::channel::ALL {
        let init = if label == farwing_protocol::peer::channel::DGRAM {
            webrtc::data_channel::data_channel_init::RTCDataChannelInit {
                ordered: Some(false),
                max_retransmits: Some(0),
                ..Default::default()
            }
        } else {
            webrtc::data_channel::data_channel_init::RTCDataChannelInit {
                ordered: Some(true),
                ..Default::default()
            }
        };
        data_channels.push(
            pc.create_data_channel(label, Some(init))
                .await
                .with_context(|| format!("create data channel {label}"))?,
        );
    }

    for channel in &data_channels {
        let reply_channel = std::sync::Arc::clone(channel);
        channel.on_message(Box::new(move |message| {
            let reply_channel = std::sync::Arc::clone(&reply_channel);
            Box::pin(async move {
                use prost::Message as _;
                let Ok((header, body)) = farwing_protocol::peer::decode(&message.data) else {
                    log::info!(
                        "data channel message is not a Farwing frame: {} bytes",
                        message.data.len()
                    );
                    return;
                };
                if header.frame_type() != Some(farwing_protocol::peer::FrameType::Hello) {
                    log::debug!("data channel frame kind={:?}", header.frame_type());
                    return;
                }
                let Ok(hello) = farwing_protocol::peer::Hello::decode(body) else {
                    log::warn!("decode peer HELLO failed");
                    return;
                };
                log::info!(
                    "peer HELLO response={} protocol={} features={:?}",
                    header.is_response(),
                    hello.protocol_version,
                    hello.features.len()
                );
                if header.is_response() {
                    return;
                }
                let our = farwing_protocol::peer::Hello::new(
                    env!("CARGO_PKG_VERSION"),
                    controller_features(),
                );
                let frame = farwing_protocol::peer::encode(
                    farwing_protocol::peer::FrameType::Hello,
                    farwing_protocol::peer::flags::RESPONSE,
                    header.request_id,
                    &our.encode_to_vec(),
                );
                if reply_channel
                    .send(&bytes::Bytes::from(frame))
                    .await
                    .is_err()
                {
                    log::warn!("send peer HELLO response failed");
                } else {
                    log::info!("answered peer HELLO request");
                }
            })
        }));
        let hello_channel = std::sync::Arc::clone(channel);
        channel.on_open(Box::new(move || {
            let hello_channel = std::sync::Arc::clone(&hello_channel);
            Box::pin(async move {
                use prost::Message as _;
                let hello = farwing_protocol::peer::Hello::new(
                    env!("CARGO_PKG_VERSION"),
                    controller_features(),
                );
                let frame = farwing_protocol::peer::encode(
                    farwing_protocol::peer::FrameType::Hello,
                    0,
                    1,
                    &hello.encode_to_vec(),
                );
                if hello_channel
                    .send(&bytes::Bytes::from(frame))
                    .await
                    .is_err()
                {
                    log::warn!("send controller HELLO failed");
                } else {
                    log::info!("sent controller HELLO");
                }
            })
        }));
    }

    let counters = std::sync::Arc::new(ReceiverCounters::default());
    let (video_sender, video_frames) =
        spawn_h264_decoder(display, std::sync::Arc::clone(&counters));
    // The receiver reports on the session channel, the one the host reads
    // `SESSION` frames from.
    if let Some(session_channel) = data_channels
        .iter()
        .find(|channel| channel.label() == farwing_protocol::peer::channel::SESSION)
        .cloned()
    {
        spawn_stats_reporter(session_channel, std::sync::Arc::clone(&counters));
    }
    let receive_counters = std::sync::Arc::clone(&counters);
    let track_sender = video_sender.clone();
    let keyframe_pc = std::sync::Arc::clone(&pc);
    pc.on_track(Box::new(move |track, _, _| {
        if track.kind() != RTPCodecType::Video {
            // The host's offer negotiates audio too, and it sends it. Nothing
            // plays it yet, but the packets have to be *read*: the transport
            // feedback is produced per stream, so an unread track is a stream
            // of transport-wide sequence numbers the host never hears about —
            // goog_cc then reads half its own packets as lost and pins the
            // session to the minimum bitrate. Reading and dropping keeps the
            // feedback dense until audio playback exists.
            log::info!("draining remote {} track id={}", track.kind(), track.id());
            return Box::pin(async move {
                while track.read_rtp().await.is_ok() {}
            });
        }
        let video_sender = track_sender.clone();
        let ssrc = track.ssrc();
        log::info!(
            "video track id={} stream={} ssrc={ssrc}",
            track.id(),
            track.stream_id()
        );
        if track.id() != "video_0" {
            return Box::pin(async move {});
        }
        // Keyframes are asked for, not sprayed: an IDR at 1080p is tens of
        // times a predicted frame, so asking every two seconds forever spends
        // the link on keyframes and starves the frames in between. The
        // depacketizer asks when it needs one (a lost slice, a decode error,
        // a stream that has not started); `keyframe_requests` rate-limits
        // those asks so a broken link cannot turn into a keyframe storm.
        let keyframe_requests = std::sync::Arc::new(KeyframeRequests::new());
        let request_keyframe = std::sync::Arc::clone(&keyframe_requests);
        let pli_pc = std::sync::Arc::clone(&keyframe_pc);
        tokio::spawn(async move {
            while let Some(()) = request_keyframe.next_request().await {
                use webrtc::rtcp::packet::Packet as RtcpPacket;
                let pli: Box<dyn RtcpPacket + Send + Sync> = Box::new(
                    webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication {
                        sender_ssrc: 1,
                        media_ssrc: ssrc,
                    },
                );
                if pli_pc.write_rtcp(&[pli]).await.is_err() {
                    break;
                }
                log::debug!("requested video keyframe ssrc={ssrc}");
            }
        });
        let keyframe_requests = std::sync::Arc::clone(&keyframe_requests);
        let receive_counters = std::sync::Arc::clone(&receive_counters);
        let nack_pc = std::sync::Arc::clone(&keyframe_pc);
        Box::pin(async move {
            use webrtc::rtcp::packet::Packet as RtcpPacket;
            use webrtc::rtcp::transport_feedbacks::transport_layer_nack::{
                TransportLayerNack, nack_pairs_from_sequence_numbers,
            };
            let mut depacketizer = H264Depacketizer::new();
            let mut expected: Option<u16> = None;
            let mut pending = std::collections::BTreeMap::new();
            let mut last_nack = std::time::Instant::now();
            // Nothing decodable has arrived yet: ask once so the stream can
            // start even if the host's first IDR predates the answer.
            if depacketizer.awaiting_keyframe() {
                keyframe_requests.request();
            }
            while let Ok((packet, _)) = track.read_rtp().await {
                let sequence = packet.header.sequence_number;
                let mut ready = Vec::new();
                match expected {
                    None => {
                        expected = Some(sequence.wrapping_add(1));
                        ready.push(packet);
                    }
                    Some(want) if sequence == want => {
                        expected = Some(sequence.wrapping_add(1));
                        ready.push(packet);
                    }
                    Some(want) => {
                        let ahead = sequence.wrapping_sub(want);
                        if ahead >= 0x8000 {
                            continue;
                        }
                        pending.insert(sequence, packet);
                        if last_nack.elapsed() >= std::time::Duration::from_millis(50) {
                            let missing: Vec<u16> = (0..ahead.min(64))
                                .map(|offset| want.wrapping_add(offset))
                                .collect();
                            let nack: Box<dyn RtcpPacket + Send + Sync> =
                                Box::new(TransportLayerNack {
                                    sender_ssrc: 1,
                                    media_ssrc: ssrc,
                                    nacks: nack_pairs_from_sequence_numbers(&missing),
                                });
                            if nack_pc.write_rtcp(&[nack]).await.is_err() {
                                return;
                            }
                            last_nack = std::time::Instant::now();
                        }
                        // Jitter, not loss, rarely holds a packet this long:
                        // giving up on `want` has to drop everything queued
                        // behind it too, or the buffer stays full of packets
                        // the new `expected` has already passed and stalls
                        // again on the next arrival.
                        if pending.len() > 128 {
                            log::warn!("video reorder buffer overflow; skipping to {sequence}");
                            // The skipped packets are gone: the decoder needs
                            // a fresh IDR to resynchronise.
                            keyframe_requests.request();
                            expected = Some(sequence.wrapping_add(1));
                            ready.push(pending.remove(&sequence).unwrap());
                            // Every other queued packet is older than the
                            // one we jump to; keeping them would only make
                            // the next arrival overflow again.
                            for _ in 0..pending.len() {
                                receive_counters.dropped();
                            }
                            pending.clear();
                        } else {
                            continue;
                        }
                    }
                }
                while let Some(want) = expected {
                    let Some(next) = pending.remove(&want) else {
                        break;
                    };
                    expected = Some(want.wrapping_add(1));
                    ready.push(next);
                }
                for packet in ready {
                    if let Some(access_unit) =
                        depacketizer.push(&packet.payload, packet.header.marker)
                    {
                        // `ReceiverStats::receive_fps` is frames per second: the
                        // host divides it by `decode_fps` to cap the stream, and
                        // counting RTP packets here made a healthy 30 fps stream
                        // look ten times behind its own decoder.
                        receive_counters.received();
                        if video_sender
                            .send(DecodeCommand::AccessUnit(access_unit))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if depacketizer.take_keyframe_request() {
                    keyframe_requests.request();
                }
            }
        })
    }));

    let (candidate_tx, candidate_rx) = tokio::sync::mpsc::unbounded_channel();
    pc.on_ice_candidate(Box::new(move |candidate| {
        let candidate_tx = candidate_tx.clone();
        Box::pin(async move {
            if let Some(candidate) = candidate {
                if let Ok(json) = candidate.to_json() {
                    let _ = candidate_tx.send(json);
                }
            }
        })
    }));

    let offer = pc.create_offer(None).await.context("create SDP offer")?;
    let wire = sign_controller_sdp(&key, &started.session_id, &attempt_id, &offer.sdp)?;
    pc.set_local_description(offer)
        .await
        .context("install local SDP")?;
    let description = farwing_protocol::realtime::RtcDescription {
        attempt_id: attempt_id.clone(),
        restart: false,
        network: farwing_protocol::realtime::network::ALL,
        sdp: wire,
    };
    let envelope = Envelope::new(farwing_protocol::realtime::types::RTC_OFFER, description)
        .with_sid(&started.session_id);
    socket
        .send(Message::Text(envelope.encode().into()))
        .await
        .context("send rtc.offer")?;

    Ok((
        socket,
        ControllerSessionInfo {
            session_id: started.session_id,
            host_device_id: started.host.device_id,
            host_public_key: started.host.public_key,
            target_alias: created.target_alias,
            grants: started.grants,
            attempt_id,
            video: None,
            counters: std::sync::Arc::clone(&counters),
        },
        pc,
        candidate_rx,
        data_channels,
        video_sender,
        video_frames,
    ))
}

fn sdp_fingerprints(sdp: &str) -> Vec<String> {
    let mut values: Vec<String> = sdp
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("a=fingerprint:"))
        .map(|value| value.trim().to_ascii_lowercase())
        .collect();
    values.sort();
    values.dedup();
    values
}

fn insert_sdp_attribute(sdp: &str, attribute: &str) -> String {
    let newline = if sdp.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{attribute}{newline}");
    match sdp.find(&format!("{newline}m=")) {
        Some(index) => {
            let at = index + newline.len();
            format!("{}{}{}", &sdp[..at], line, &sdp[at..])
        }
        None => format!("{sdp}{line}"),
    }
}

fn sign_controller_sdp(
    key: &DeviceKey,
    session_id: &str,
    attempt_id: &str,
    sdp: &str,
) -> Result<String> {
    let fingerprints = sdp_fingerprints(sdp);
    if fingerprints.is_empty() {
        bail!("local SDP has no DTLS fingerprint");
    }
    let signature = key.sign(&crypto::dtls_identity_message(
        session_id,
        attempt_id,
        "controller",
        &fingerprints,
    ));
    Ok(insert_sdp_attribute(
        sdp,
        &format!("a=x-farwing-identity:{signature}"),
    ))
}

fn verify_host_sdp(host_key: &str, session_id: &str, attempt_id: &str, sdp: &str) -> Result<()> {
    let fingerprints = sdp_fingerprints(sdp);
    if fingerprints.is_empty() {
        bail!("host SDP has no DTLS fingerprint");
    }
    let signature = sdp
        .lines()
        .find_map(|line| line.trim_end().strip_prefix("a=x-farwing-identity:"))
        .context("host SDP is not identity-signed")?
        .trim();
    crypto::verify(
        host_key,
        &crypto::dtls_identity_message(session_id, attempt_id, "host", &fingerprints),
        signature,
    )
    .context("host SDP identity signature is invalid")?;
    Ok(())
}

async fn open_controller_socket(
    endpoint: &str,
    ticket: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let mut request = endpoint
        .into_client_request()
        .context("build controller WebSocket request")?;
    let headers = request.headers_mut();
    headers.insert(
        tokio_tungstenite::tungstenite::http::HeaderName::from_static(
            farwing_protocol::headers::PROTOCOL,
        ),
        tokio_tungstenite::tungstenite::http::HeaderValue::from(farwing_protocol::PROTOCOL_VERSION),
    );
    headers.insert(
        tokio_tungstenite::tungstenite::http::HeaderName::from_static(
            farwing_protocol::headers::TICKET,
        ),
        tokio_tungstenite::tungstenite::http::HeaderValue::from_str(ticket)
            .context("invalid controller ticket")?,
    );

    let uri = request.uri().clone();
    let host = uri.host().context("controller URL has no host")?.to_owned();
    let port = uri.port_u16().unwrap_or(443);
    let tcp = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .context("connect controller TCP")?;
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config()?));
    let name =
        rustls::pki_types::ServerName::try_from(host).context("controller TLS server name")?;
    let tls = connector
        .connect(name, tcp)
        .await
        .context("controller TLS handshake")?;
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(farwing_protocol::limits::MAX_WS_FRAME * 2))
        .max_frame_size(Some(farwing_protocol::limits::MAX_WS_FRAME * 2));
    let (socket, _) = tokio_tungstenite::client_async_with_config(request, tls, Some(config))
        .await
        .context("controller WebSocket handshake")?;
    Ok(socket)
}

/// Create, start and hold a controller session. The first message reports
/// whether `session.start` was acknowledged; the task then keeps the realtime
/// link alive until the session ends or the task is aborted.
pub async fn controller_connect(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    target_device_id: String,
    display: (u32, u32),
    sender: std::sync::mpsc::Sender<Result<ControllerSessionInfo, String>>,
) {
    use farwing_protocol::realtime::{Envelope, Ping, RtcCandidate, RtcDescription, types};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

    let (socket, mut info, pc, mut candidates, _data_channels, decoder_sender, video_frames) =
        match controller_session(&server, &token, data_dir, &target_device_id, display).await {
            Ok(value) => value,
            Err(error) => {
                let _ = sender.send(Err(format!("{error:#}")));
                return;
            }
        };
    let session_id = info.session_id.clone();
    let attempt_id = info.attempt_id.clone();
    let host_key = info.host_public_key.clone();
    info.video = Some(video_frames);
    let _ = sender.send(Ok(info));
    log::info!("controller session started: {session_id}");

    let (mut sink, mut reader) = socket.split();
    let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(20));
    loop {
        tokio::select! {
            candidate = candidates.recv() => {
                let Some(candidate) = candidate else { continue };
                let candidate = farwing_protocol::realtime::Candidate {
                    candidate: candidate.candidate,
                    sdp_mid: candidate.sdp_mid,
                    sdp_mline_index: candidate.sdp_mline_index,
                    username_fragment: candidate.username_fragment,
                };
                let envelope = Envelope::new(
                    types::RTC_CANDIDATE,
                    RtcCandidate { attempt_id: attempt_id.clone(), candidate },
                ).with_sid(&session_id);
                if sink.send(Message::Text(envelope.encode().into())).await.is_err() {
                    return;
                }
            }
            message = reader.next() => {
                let Some(message) = message else {
                    log::info!("controller session socket closed: {session_id}");
                    return;
                };
                let message = match message {
                    Ok(message) => message,
                    Err(error) => {
                        log::warn!("controller session read failed: {error:#}");
                        return;
                    }
                };
                match message {
                    Message::Close(_) => {
                        log::info!("controller session closed: {session_id}");
                        return;
                    }
                    Message::Ping(payload) => {
                        let _ = sink.send(Message::Pong(payload)).await;
                    }
                    Message::Text(text) => {
                        let Ok(envelope) = Envelope::decode(&text) else {
                            continue;
                        };
                        match envelope.kind.as_str() {
                            types::PING => {
                                let pong = Envelope {
                                    kind: types::PONG.to_owned(),
                                    ..envelope
                                };
                                let _ = sink.send(Message::Text(pong.encode().into())).await;
                            }
                            types::RTC_ANSWER => {
                                let answer: RtcDescription = match envelope.body() {
                                    Ok(answer) => answer,
                                    Err(error) => {
                                        log::warn!("decode rtc.answer failed: {error}");
                                        continue;
                                    }
                                };
                                if answer.attempt_id != attempt_id {
                                    continue;
                                }
                                let seed = sdp_h264_seed(&answer.sdp);
                                log::info!("host SDP h264 seed present={}", seed.is_some());
                                if let Some(seed) = seed {
                                    let _ = decoder_sender.send(DecodeCommand::Seed(seed));
                                }
                                if let Err(error) = verify_host_sdp(
                                    &host_key,
                                    &session_id,
                                    &attempt_id,
                                    &answer.sdp,
                                ) {
                                    log::warn!("host SDP rejected: {error:#}");
                                    continue;
                                }
                                log::debug!(
                                    "host answer m-lines: {:?}",
                                    answer
                                        .sdp
                                        .lines()
                                        .filter(|line| line.starts_with("m=")
                                            || line.starts_with("a=mid:")
                                            || line.starts_with("a=sendonly")
                                            || line.starts_with("a=recvonly")
                                            || line.starts_with("a=sendrecv")
                                            || line.starts_with("a=inactive"))
                                        .collect::<Vec<_>>()
                                );
                                match RTCSessionDescription::answer(answer.sdp) {
                                    Ok(answer) => {
                                        if let Err(error) = pc.set_remote_description(answer).await {
                                            log::warn!("install answer failed: {error}");
                                        } else {
                                            log::info!("controller installed WebRTC answer");
                                        }
                                    }
                                    Err(error) => log::warn!("parse answer failed: {error}"),
                                }
                            }
                            types::RTC_CANDIDATE => {
                                let candidate: RtcCandidate = match envelope.body() {
                                    Ok(candidate) => candidate,
                                    Err(error) => {
                                        log::warn!("decode rtc.candidate failed: {error}");
                                        continue;
                                    }
                                };
                                if candidate.attempt_id != attempt_id {
                                    continue;
                                }
                                let candidate = webrtc::ice_transport::ice_candidate::RTCIceCandidateInit {
                                    candidate: candidate.candidate.candidate,
                                    sdp_mid: candidate.candidate.sdp_mid,
                                    sdp_mline_index: candidate.candidate.sdp_mline_index,
                                    username_fragment: candidate.candidate.username_fragment,
                                };
                                if let Err(error) = pc.add_ice_candidate(candidate).await {
                                    log::warn!("add host candidate failed: {error}");
                                }
                            }
                            types::SESSION_ENDED => {
                                let reason = envelope
                                    .body::<farwing_protocol::realtime::SessionEnd>()
                                    .map(|end| end.reason)
                                    .unwrap_or_default();
                                log::warn!("controller session ended: {session_id} reason={reason}");
                                return;
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick() => {
                let ping = Envelope::new(types::PING, Ping { t: now_ms() });
                if sink.send(Message::Text(ping.encode().into())).await.is_err() {
                    return;
                }
            }
        }
    }
}

// -------------------------------------------------------- H.264 video path

/// Report receive health to the host once a second, as the desktop controller
/// does. Without it the host has no idea a phone is falling behind and keeps
/// encoding frames the receiver cannot show.
fn spawn_stats_reporter(
    channel: std::sync::Arc<webrtc::data_channel::RTCDataChannel>,
    counters: std::sync::Arc<ReceiverCounters>,
) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if channel.ready_state()
                == webrtc::data_channel::data_channel_state::RTCDataChannelState::Closed
            {
                break;
            }
            let Some(stats) = counters.snapshot() else {
                continue;
            };
            let frame = receiver_stats_frame(&stats);
            if channel.send(&bytes::Bytes::from(frame)).await.is_err() {
                break;
            }
        }
    });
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
    fn varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value as u8 & 0x7f) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }
    fn tag(out: &mut Vec<u8>, field: u32, wire: u8) {
        varint(out, u64::from((field << 3) | u32::from(wire)));
    }
    fn float(out: &mut Vec<u8>, field: u32, value: f32) {
        tag(out, field, 5);
        out.extend_from_slice(&value.to_bits().to_le_bytes());
    }
    // `SessionMessage` (tag 7 = ReceiverStats), then its five fields.
    let mut stats_body = Vec::new();
    float(&mut stats_body, 1, stats.receive_fps);
    float(&mut stats_body, 2, stats.decode_fps);
    float(&mut stats_body, 3, stats.render_fps);
    float(&mut stats_body, 4, stats.decode_delay_ms);
    if stats.dropped_frames > 0 {
        tag(&mut stats_body, 5, 0);
        varint(&mut stats_body, u64::from(stats.dropped_frames));
    }
    let mut message = Vec::new();
    tag(&mut message, 7, 2);
    varint(&mut message, stats_body.len() as u64);
    message.extend_from_slice(&stats_body);
    // A push: request ID 0, no flags.
    farwing_protocol::peer::encode(farwing_protocol::peer::FrameType::Session, 0, 0, &message)
}

/// Asks for keyframes, throttled. A lossy link must not turn every lost packet
/// into a PLI: at 1080p one IDR costs far more than the frame it repairs.
pub(crate) struct KeyframeRequests {
    notify: tokio::sync::Notify,
    last: std::sync::Mutex<Option<std::time::Instant>>,
    stopped: std::sync::atomic::AtomicBool,
}

/// The shortest gap between two keyframe requests. One IDR per second is
/// already an expensive stream; more is a keyframe storm.
const KEYFRAME_REQUEST_MIN_GAP: std::time::Duration = std::time::Duration::from_millis(750);

impl KeyframeRequests {
    pub(crate) fn new() -> Self {
        Self {
            notify: tokio::sync::Notify::new(),
            last: std::sync::Mutex::new(None),
            stopped: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Ask for a keyframe. A request inside the minimum gap is dropped, not
    /// queued: a burst of losses must produce one PLI.
    pub(crate) fn request(&self) {
        self.notify.notify_one();
    }

    async fn next_request(&self) -> Option<()> {
        use std::sync::atomic::Ordering;
        loop {
            self.notify.notified().await;
            if self.stopped.load(Ordering::Acquire) {
                return None;
            }
            let wait = {
                let last = self.last.lock().unwrap_or_else(|error| error.into_inner());
                last.map(|at| KEYFRAME_REQUEST_MIN_GAP.saturating_sub(at.elapsed()))
            };
            if let Some(wait) = wait.filter(|wait| !wait.is_zero()) {
                tokio::time::sleep(wait).await;
                if self.stopped.load(Ordering::Acquire) {
                    return None;
                }
            }
            let mut last = self.last.lock().unwrap_or_else(|error| error.into_inner());
            *last = Some(std::time::Instant::now());
            return Some(());
        }
    }

    fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        self.notify.notify_one();
    }
}

/// Minimal RFC 6184 depacketizer: single NAL, STAP-A and FU-A, emitted as one
/// Annex-B access unit per RTP marker.
struct H264Depacketizer {
    au: Vec<u8>,
    fragment: Option<Vec<u8>>,
    frames: usize,
    /// An access unit without an IDR cannot be decoded by the caller, and
    /// neither can anything predicted from it.
    awaiting_keyframe: bool,
    /// Set for the frame loop to turn into one keyframe request.
    request_keyframe: bool,
    /// A fragment went missing inside the access unit being assembled.
    incomplete: bool,
}

impl H264Depacketizer {
    fn new() -> Self {
        Self {
            au: Vec::new(),
            fragment: None,
            frames: 0,
            awaiting_keyframe: true,
            request_keyframe: false,
            incomplete: false,
        }
    }

    /// Whether a decodable picture has not arrived yet.
    fn awaiting_keyframe(&self) -> bool {
        self.awaiting_keyframe
    }

    /// Whether this access unit holds an IDR slice (type 5).
    fn au_has_idr(&self) -> bool {
        self.au_nal_types().contains(&5)
    }

    /// The NAL unit types of the access unit being assembled.
    fn au_nal_types(&self) -> Vec<u8> {
        let mut types = Vec::new();
        let mut at = 0;
        while at + 4 <= self.au.len() {
            if self.au[at..at + 4] == [0, 0, 0, 1] && at + 5 <= self.au.len() {
                types.push(self.au[at + 4] & 0x1f);
                at += 5;
            } else {
                at += 1;
            }
        }
        types
    }

    /// Whether the last access unit asked for a keyframe.
    fn take_keyframe_request(&mut self) -> bool {
        std::mem::take(&mut self.request_keyframe)
    }

    fn append_nal(&mut self, nal: &[u8]) {
        if nal.is_empty() {
            return;
        }
        self.au.extend_from_slice(&[0, 0, 0, 1]);
        self.au.extend_from_slice(nal);
    }

    fn push(&mut self, payload: &[u8], marker: bool) -> Option<Vec<u8>> {
        let first = *payload.first()?;
        let kind = first & 0x1f;
        match kind {
            24 => {
                let mut at = 1;
                while at + 2 <= payload.len() {
                    let len = u16::from_be_bytes([payload[at], payload[at + 1]]) as usize;
                    at += 2;
                    if at + len > payload.len() {
                        // The aggregate names a NAL the packet does not hold.
                        self.incomplete = true;
                        break;
                    }
                    self.append_nal(&payload[at..at + len]);
                    at += len;
                }
            }
            28 => {
                if payload.len() < 2 {
                    return None;
                }
                let header = payload[1];
                let start = header & 0x80 != 0;
                let end = header & 0x40 != 0;
                if start {
                    let mut nal = Vec::with_capacity(payload.len());
                    nal.push((first & 0xe0) | (header & 0x1f));
                    nal.extend_from_slice(&payload[2..]);
                    self.fragment = Some(nal);
                } else if let Some(nal) = &mut self.fragment {
                    nal.extend_from_slice(&payload[2..]);
                } else {
                    // A continuation whose head was lost: the NAL is gone.
                    self.incomplete = true;
                }
                if end {
                    if let Some(nal) = self.fragment.take() {
                        self.append_nal(&nal);
                    } else {
                        self.incomplete = true;
                    }
                }
            }
            1..=23 => self.append_nal(payload),
            _ => {}
        }
        if marker && !self.au.is_empty() {
            self.frames += 1;
            let idr = self.au_has_idr();
            if self.awaiting_keyframe && idr {
                self.awaiting_keyframe = false;
                log::info!("H.264 stream started at access unit {}", self.frames);
            } else if self.awaiting_keyframe {
                // Predicted pictures before the first IDR are undecodable;
                // dropping them here keeps the decoder's queue shallow.
                self.au.clear();
                self.fragment = None;
                if self.frames == 1 || self.frames % 60 == 0 {
                    self.request_keyframe = true;
                    log::info!(
                        "H.264 waiting for the first IDR; skipped {} access units",
                        self.frames
                    );
                }
                return None;
            } else if !idr && self.incomplete {
                // A fragmented NAL never completed: the picture is missing
                // part of itself and every picture after it predicts from it.
                self.awaiting_keyframe = true;
                self.request_keyframe = true;
                self.au.clear();
                self.fragment = None;
                self.incomplete = false;
                log::warn!("H.264 lost a fragment; waiting for the next IDR");
                return None;
            } else if idr {
                // An IDR repairs whatever came before it.
                self.incomplete = false;
            }
            if self.frames <= 5 {
                let types = self.au_nal_types();
                log::info!(
                    "H.264 AU {} nals={types:?} bytes={}",
                    self.frames,
                    self.au.len()
                );
            }
            Some(std::mem::take(&mut self.au))
        } else {
            None
        }
    }
}

pub(crate) enum DecodeCommand {
    Seed(Vec<u8>),
    AccessUnit(Vec<u8>),
}

/// The decoder opens for the picture the host may send — the phone's own
/// screen, because the host never encodes above what the controller reports —
/// and renders at that size.
fn spawn_h264_decoder(
    display: (u32, u32),
    counters: std::sync::Arc<ReceiverCounters>,
) -> (
    std::sync::mpsc::Sender<DecodeCommand>,
    std::sync::mpsc::Receiver<VideoFrame>,
) {
    let (sender, receiver) = std::sync::mpsc::channel::<DecodeCommand>();
    let (frame_sender, frame_receiver) = std::sync::mpsc::sync_channel::<VideoFrame>(2);
    #[cfg(target_os = "android")]
    {
        crate::media_codec::spawn(receiver, frame_sender, counters, display);
        (sender, frame_receiver)
    }
    #[cfg(not(target_os = "android"))]
    {
        // The fallback decodes in-process and does not need the panel size.
        let _ = display;
        let _ = std::thread::Builder::new()
        .name("farwing-h264".to_owned())
        .spawn(move || {
            let counters = counters;
            let mut decoder = farwing_h264::stream::Decoder::new();
            let mut token = 0_u64;
            let mut decoded = 0_u64;
            let mut started = false;
            let mut skipped = 0_u64;
            while let Ok(command) = receiver.recv() {
                match command {
                    DecodeCommand::Seed(extra) => match decoder.seed(&extra) {
                        Ok(()) => log::info!("H.264 decoder seeded with {} bytes", extra.len()),
                        Err(error) => log::warn!("H.264 decoder seed failed: {error:?}"),
                    },
                    DecodeCommand::AccessUnit(au) => {
                        let types = h264_nal_types(&au);
                        if !types.is_empty() && types.iter().all(|kind| matches!(kind, 7 | 8)) {
                            match decoder.seed(&au) {
                                Ok(()) => log::info!("H.264 decoder seeded from in-band SPS/PPS"),
                                Err(error) => log::warn!("H.264 in-band seed failed: {error:?}"),
                            }
                            continue;
                        }
                        if !started {
                            if types.contains(&5) {
                                started = true;
                                log::info!("H.264 IDR received; starting decode");
                            } else {
                                skipped += 1;
                                if skipped == 1 || skipped % 120 == 0 {
                                    log::info!("H.264 waiting for IDR; skipped {skipped} access units");
                                }
                                continue;
                            }
                        }
                        token += 1;
                        match decoder.submit(&au, token) {
                            Ok(outputs) => {
                                for output in outputs {
                                    decoded += 1;
                                    counters.decoded(std::time::Duration::ZERO);
                                    let log_this = decoded == 1 || decoded % 120 == 0;
                                    if log_this {
                                        let picture = &output.picture;
                                        let crop = picture.crop;
                                        let mut packed = Vec::new();
                                        let nv12 = picture.chroma
                                            == farwing_h264::picture::Chroma::Yuv420;
                                        if nv12 && picture.pack_into(&mut packed).is_ok() {
                                            let sample = packed
                                                .iter()
                                                .step_by((packed.len() / 16).max(1))
                                                .fold(0_u64, |sum, byte| sum + u64::from(*byte));
                                            log::info!(
                                                "decoded H.264 frame {decoded} {}x{} checksum={sample}",
                                                crop.width,
                                                crop.height
                                            );
                                            let rgba = nv12_to_rgba(&packed, crop.width, crop.height);
                                            if frame_sender
                                                .try_send(VideoFrame {
                                                    width: crop.width,
                                                    height: crop.height,
                                                    rgba,
                                                })
                                                .is_err()
                                            {
                                                counters.dropped();
                                            }
                                        } else {
                                            log::info!(
                                                "decoded H.264 frame {decoded} {}x{} chroma={:?}",
                                                crop.width,
                                                crop.height,
                                                picture.chroma
                                            );
                                        }
                                    }
                                }
                            }
                            Err(error) => {
                                if started {
                                    started = false;
                                    log::warn!("H.264 decode failed; waiting for the next IDR: {error:?}");
                                } else if decoded == 0 || token % 60 == 0 {
                                    log::warn!("H.264 decode waiting for keyframe: {error:?}");
                                }
                            }
                        }
                    }
                }
            }
        });
        (sender, frame_receiver)
    }
}

#[cfg(not(target_os = "android"))]
fn nv12_to_rgba(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let y_size = width * height;
    if data.len() < y_size + y_size / 2 {
        return vec![0; width * height * 4];
    }
    let mut out = vec![0_u8; width * height * 4];
    for row in 0..height {
        for col in 0..width {
            let y = i32::from(data[row * width + col]) - 16;
            let uv = y_size + (row / 2) * width + (col / 2) * 2;
            let u = i32::from(data[uv]) - 128;
            let v = i32::from(data[uv + 1]) - 128;
            let r = ((298 * y + 409 * v + 128) >> 8).clamp(0, 255);
            let g = ((298 * y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255);
            let b = ((298 * y + 516 * u + 128) >> 8).clamp(0, 255);
            let at = (row * width + col) * 4;
            out[at] = r as u8;
            out[at + 1] = g as u8;
            out[at + 2] = b as u8;
            out[at + 3] = 255;
        }
    }
    out
}

#[cfg(not(target_os = "android"))]
fn h264_nal_types(au: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut at = 0;
    while at + 4 <= au.len() {
        if au[at..at + 4] == [0, 0, 0, 1] && at + 5 <= au.len() {
            types.push(au[at + 4] & 0x1f);
            at += 5;
        } else {
            at += 1;
        }
    }
    types
}

fn sdp_h264_seed(sdp: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let value = sdp
        .lines()
        .find_map(|line| line.split("sprop-parameter-sets=").nth(1))?
        .split(';')
        .next()?
        .trim();
    let mut seed = Vec::new();
    for part in value.split(',') {
        if let Ok(nal) = base64::engine::general_purpose::STANDARD.decode(part.trim()) {
            seed.extend_from_slice(&[0, 0, 0, 1]);
            seed.extend_from_slice(&nal);
        }
    }
    (!seed.is_empty()).then_some(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offer decides everything the host sends: a pinned 640x360 at a
    /// fixed bitrate is what kept this controller at the smallest tier, and a
    /// decoder claim larger than the panel invites a tier that will not decode.
    #[test]
    fn the_offer_asks_for_automatic_quality_at_the_real_screen() {
        let display = (1080, 2400);
        let offer = offer_options(display);
        let stream = offer.stream.expect("the offer states its stream");
        assert_eq!(
            stream.quality,
            farwing_protocol::session::Quality::Auto,
            "a custom bitrate pins the session regardless of the link"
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
            let offer = offer_options(display);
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
