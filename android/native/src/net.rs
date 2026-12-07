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

#[derive(Clone, Debug)]
pub struct ControllerSessionInfo {
    pub session_id: String,
    pub host_device_id: String,
    pub host_public_key: String,
    pub target_alias: String,
    pub grants: Vec<String>,
    pub attempt_id: String,
}

/// Connect the controller WebSocket, complete `session.start`, and send
/// the first signed WebRTC offer.
async fn controller_session(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    target_device_id: &str,
) -> Result<(
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>,
    ControllerSessionInfo,
    std::sync::Arc<webrtc::peer_connection::RTCPeerConnection>,
    tokio::sync::mpsc::UnboundedReceiver<webrtc::ice_transport::ice_candidate::RTCIceCandidateInit>,
    Vec<std::sync::Arc<webrtc::data_channel::RTCDataChannel>>,
)> {
    use farwing_protocol::realtime::{Envelope, SessionStart, types};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use webrtc::api::APIBuilder;
    use webrtc::api::media_engine::MediaEngine;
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
        options: farwing_protocol::session::ConnectOptions {
            decoders: vec![farwing_protocol::session::Decoder {
                codec: farwing_protocol::session::Codec::H264,
                chroma444: false,
                bit10: false,
                width: 1280,
                height: 720,
                hardware: true,
                av1_visible_size: false,
            }],
            ..Default::default()
        },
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

    let mut media = MediaEngine::default();
    media.register_default_codecs()?;
    let api = APIBuilder::new().with_media_engine(media).build();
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
    pc.add_transceiver_from_kind(RTPCodecType::Audio, Some(transceiver()))
        .await
        .context("add receive audio transceiver")?;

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
        },
        pc,
        candidate_rx,
        data_channels,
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
    sender: std::sync::mpsc::Sender<Result<ControllerSessionInfo, String>>,
) {
    use farwing_protocol::realtime::{Envelope, Ping, RtcCandidate, RtcDescription, types};
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

    let (socket, info, pc, mut candidates, _data_channels) =
        match controller_session(&server, &token, data_dir, &target_device_id).await {
            Ok(value) => value,
            Err(error) => {
                let _ = sender.send(Err(format!("{error:#}")));
                return;
            }
        };
    let session_id = info.session_id.clone();
    let attempt_id = info.attempt_id.clone();
    let host_key = info.host_public_key.clone();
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
                                if let Err(error) = verify_host_sdp(
                                    &host_key,
                                    &session_id,
                                    &attempt_id,
                                    &answer.sdp,
                                ) {
                                    log::warn!("host SDP rejected: {error:#}");
                                    continue;
                                }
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
