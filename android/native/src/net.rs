//! Android Keystore identity and UI projection of the shared account/session APIs.
use crate::auth_flow::{
    AuthStage, api_is_bad_credentials, api_is_pin_changed, api_is_timeout, api_status_of,
    retires_session,
};
pub(crate) use crate::auth_flow::{ListError, LoginError, PresenceStatus, RestoreError};
use crate::cert_pin::{self, CertProbeError, ReqwestFailure, ServerCertInfo};
use crate::secret_store::{
    DEVICE_KEY_ENTRY, SESSION_TOKEN_ENTRY, SecretStore, default_secret_store,
};
use crate::{control::ControlChannel, prefs, ui::devices::DeviceRow, video_output};
use anyhow::{Context, Result, ensure};
use farwing_client_core::account::login::Credentials;
use farwing_client_core::features::stream_control::controller::{
    StreamControlPreferences, StreamControlSettings, StreamQuality, handle::StreamControlHandle,
};
use farwing_client_core::{
    account::{
        api::{ApiFailure, ClientIdentity, DeviceInfo, DeviceList, ErrorCode, ServerApi},
        server::ServerConfig,
    },
    session::{
        presence,
        signal::{SignalFailure, SignalRole, SignalSession, SocketState},
    },
};
use farwing_protocol::crypto::{self, DeviceKey};
use farwing_protocol::{Platform, api};
use reqwest::{
    Method,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

mod rtc;
pub(crate) use rtc::clipboard;
pub use rtc::controller_connect;
#[cfg(test)]
pub(crate) use rtc::set_test_clipboard;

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
    /// True when Keystore could not store the seed or token and private app
    /// files hold them instead (surfaced to the user, never silent).
    pub security_fallback: bool,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IdentityFlags {
    /// Seed had to be regenerated: old device_id/server were cleared and any
    /// session token bound to the old device identity must be invalidated.
    pub key_regenerated: bool,
    /// Keystore write failed; the new seed stays in private files.
    pub fallback_plaintext: bool,
    pub migrated_to_keyring: bool,
}

fn decode_seed(text: &str) -> Option<[u8; 32]> {
    crypto::unb64(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
}

impl SavedIdentity {
    fn fresh(store: &dyn SecretStore, key_regenerated: bool) -> (Self, IdentityFlags) {
        if key_regenerated {
            // Invalidate any stale token immediately alongside identity rebuild
            // so no timing window can pair an old token with a new identity.
            let _ = store.delete(SESSION_TOKEN_ENTRY);
        }
        let mut flags = IdentityFlags {
            key_regenerated,
            ..Default::default()
        };
        let seed = DeviceKey::generate().seed();
        let encoded = crypto::b64(&seed);
        let stored = store.set(DEVICE_KEY_ENTRY, &encoded).is_ok();
        if !stored {
            flags.fallback_plaintext = true;
            log::warn!("Android Keystore unavailable; keeping the seed in private app files");
        }
        (
            Self {
                client_id: uuid::Uuid::new_v4().to_string(),
                key: if stored { String::new() } else { encoded },
                keyring: stored,
                device_id: String::new(),
                server: String::new(),
            },
            flags,
        )
    }

    fn load_or_create_with(
        store: &dyn SecretStore,
        data_dir: Option<&Path>,
    ) -> Result<(Self, IdentityFlags)> {
        let path = data_dir.map(|dir| dir.join("identity.json"));
        if let Some(path) = &path
            && path.is_file()
        {
            let bytes = std::fs::read(path).context("read Android identity")?;
            match serde_json::from_slice::<Self>(&bytes) {
                Ok(mut identity) => {
                    let mut flags = IdentityFlags::default();
                    identity.ensure_usable_key(path, store, &mut flags)?;
                    return Ok((identity, flags));
                }
                Err(error) => {
                    log::warn!("unreadable Android identity; regenerating: {error}");
                    let (fresh, mut flags) = Self::fresh(store, true);
                    flags.key_regenerated = true;
                    save_identity(path, &fresh)?;
                    return Ok((fresh, flags));
                }
            }
        }

        let (identity, flags) = Self::fresh(store, false);
        if let Some(path) = &path {
            save_identity(path, &identity)?;
        }
        Ok((identity, flags))
    }

    /// Read-only identity load for authenticated background/API calls
    /// (device list, presence loop, logout). Never creates or rewrites
    /// `identity.json`, never generates a device key and never deletes
    /// `SESSION_TOKEN_ENTRY`: only `login`/`restore` (and the UI session
    /// lifecycle they report to) may rebuild identity or retire tokens.
    fn load_for_account(data_dir: Option<&Path>, store: &dyn SecretStore) -> Option<Self> {
        let path = data_dir?.join("identity.json");
        let bytes = std::fs::read(&path).ok()?;
        let identity: Self = serde_json::from_slice(&bytes).ok()?;
        if identity.device_id.trim().is_empty() || identity.key_with(store).is_err() {
            return None;
        }
        Some(identity)
    }

    fn ensure_usable_key(
        &mut self,
        path: &Path,
        store: &dyn SecretStore,
        flags: &mut IdentityFlags,
    ) -> Result<()> {
        if self.keyring {
            let stored_ok = store
                .get(DEVICE_KEY_ENTRY)
                .ok()
                .flatten()
                .and_then(|s| decode_seed(&s))
                .is_some();
            if stored_ok {
                if !self.key.is_empty() {
                    self.key.clear();
                    save_identity(path, self)?;
                }
                return Ok(());
            }
            // Missing or undecryptable Keystore entry (e.g. backup restore or
            // wiped Keystore alias): rebuild seed and forget old device binding.
            self.regenerate_keyring(path, store, flags)
        } else if !self.key.is_empty() {
            if let Some(seed) = decode_seed(&self.key) {
                if store.set(DEVICE_KEY_ENTRY, &crypto::b64(&seed)).is_ok() {
                    self.key.clear();
                    self.keyring = true;
                    flags.migrated_to_keyring = true;
                    save_identity(path, self)?;
                    log::info!("Android device key migrated to Keystore");
                } else {
                    flags.fallback_plaintext = true;
                }
                return Ok(());
            }
            // Corrupt plaintext seed: never deadlock on it.
            self.regenerate_keyring(path, store, flags)
        } else {
            self.regenerate_keyring(path, store, flags)
        }
    }

    fn regenerate_keyring(
        &mut self,
        path: &Path,
        store: &dyn SecretStore,
        flags: &mut IdentityFlags,
    ) -> Result<()> {
        // The old token is bound to the previous key/device_id: delete it in the
        // same synchronous step that replaces the seed (and writes identity.json)
        // instead of relying on a later UI error branch to clean it up.
        let _ = store.delete(SESSION_TOKEN_ENTRY);
        let seed = DeviceKey::generate().seed();
        let encoded = crypto::b64(&seed);
        if store.set(DEVICE_KEY_ENTRY, &encoded).is_ok() {
            self.key.clear();
            self.keyring = true;
        } else {
            self.key = encoded;
            self.keyring = false;
            flags.fallback_plaintext = true;
        }
        self.device_id.clear();
        self.server.clear();
        flags.key_regenerated = true;
        save_identity(path, self)
    }

    fn key_with(&self, store: &dyn SecretStore) -> Result<DeviceKey> {
        let encoded = if self.keyring {
            store
                .get(DEVICE_KEY_ENTRY)
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .context("Android Keystore has no device key")?
        } else {
            self.key.clone()
        };
        let seed = decode_seed(&encoded).context("saved Android device key is invalid")?;
        Ok(DeviceKey::from_seed(&seed))
    }

    fn client_with(&self, store: &dyn SecretStore) -> Result<ClientIdentity> {
        ClientIdentity::new(
            &self.client_id,
            &self.device_id,
            &self.key_with(store)?.seed(),
        )
    }
}

/// Fallback recovery entry: wipe device key and session token entries and
/// write a brand-new identity (`device_id`/`server` empty). With `None` data
/// dir (no persistent profile) only the secure-store entries are cleared.
pub(crate) fn reset_local_identity(data_dir: Option<&Path>, store: &dyn SecretStore) -> Result<()> {
    if let Err(error) = store.delete(DEVICE_KEY_ENTRY) {
        log::warn!("could not delete Keystore device key on reset: {error}");
    }
    if let Err(error) = store.delete(SESSION_TOKEN_ENTRY) {
        log::warn!("could not delete Keystore token on reset: {error}");
    }
    let (identity, _) = SavedIdentity::fresh(store, false);
    if let Some(dir) = data_dir {
        save_identity(&dir.join("identity.json"), &identity)?;
    }
    Ok(())
}

fn save_identity(path: &Path, identity: &SavedIdentity) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("create Android identity directory")?;
    }
    let bytes = serde_json::to_vec(identity).context("encode Android identity")?;
    std::fs::write(path, bytes).context("write Android identity")
}

// Android has no standard OpenSSL CA bundle. Supply the Mozilla roots as PEM
// to the shared HTTPS/WSS verifier, including on devices without native roots.
pub(crate) fn roots() -> String {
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

/// Non-dev `ServerConfig` resolution: explicit user pin for the canonical
/// origin (if any) plus Mozilla roots. Never auto-pins without user consent.
pub(crate) fn pinned_server_config(
    address: &str,
    pins: &BTreeMap<String, String>,
) -> Result<ServerConfig> {
    let base = ServerConfig::new(address, None, None)?;
    let pin = pins.get(base.origin()).map(String::as_str);
    ServerConfig::new(address, pin, Some(roots()))
}

pub(crate) async fn server_config(
    address: &str,
    pins: &BTreeMap<String, String>,
) -> Result<ServerConfig> {
    let resolved = pinned_server_config(address, pins)?;
    #[cfg(feature = "local-test-tls")]
    if matches!(resolved.host(), "localhost" | "127.0.0.1" | "[::1]") {
        // Loopback emulator dev override only; never writes Preferences pins.
        let probe = farwing_client_core::account::server::probe_certificate(address).await?;
        return ServerConfig::new(address, Some(&probe.sha256), None);
    }
    Ok(resolved)
}

/// Kept with its original 3-argument signature for `net::rtc` session setup.
/// Pins and identity come from disk (`preferences.json`) and the default store.
async fn account(address: &str, token: &str, dir: Option<&Path>) -> Result<ServerApi> {
    let pins = dir
        .map(|d| prefs::Store::new(d).load().certificate_pins)
        .unwrap_or_default();
    account_with(address, token, dir, &pins, default_secret_store().as_ref()).await
}

pub(crate) async fn account_with(
    address: &str,
    token: &str,
    dir: Option<&Path>,
    pins: &BTreeMap<String, String>,
    store: &dyn SecretStore,
) -> Result<ServerApi> {
    let server = server_config(address, pins).await?;
    let Some(identity) = SavedIdentity::load_for_account(dir, store) else {
        let mut failure = ApiFailure::new(
            ErrorCode::DeviceMismatch,
            "device identity was rebuilt, missing, or is not registered",
        );
        failure.status = 401;
        return Err(failure.into());
    };
    authenticated(&server, &identity, token, store)
}

fn authenticated(
    server: &ServerConfig,
    identity: &SavedIdentity,
    token: &str,
    store: &dyn SecretStore,
) -> Result<ServerApi> {
    ensure!(!token.trim().is_empty(), "bearer token must not be empty");
    let mut api = ServerApi::for_identity(server, identity.client_with(store)?)?;
    api.set_access_token(Some(token.trim()))?;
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

fn report_stage(tx: &Option<watch::Sender<AuthStage>>, stage: AuthStage) {
    if let Some(tx) = tx {
        let _ = tx.send(stage);
    }
}

/// Build an `ApiFailure` from a raw non-2xx HTTPS response using the shared
/// `ErrorEnvelope`/`ErrorBody` schema and `ErrorCode` fallback mapping.
fn api_failure_from_response(status: reqwest::StatusCode, body: &[u8]) -> ApiFailure {
    if let Ok(envelope) = serde_json::from_slice::<farwing_protocol::ErrorEnvelope>(body) {
        let body = envelope.error;
        let reason = body.reason().map(str::to_owned);
        let message: String = body
            .message
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        return ApiFailure {
            code: body.code,
            message,
            reason,
            status: status.as_u16(),
            details: body.details,
        };
    }
    let code = match status.as_u16() {
        400 => ErrorCode::BadRequest,
        401 => ErrorCode::Unauthorized,
        403 => ErrorCode::Forbidden,
        404 => ErrorCode::NotFound,
        408 => ErrorCode::Timeout,
        409 => ErrorCode::Conflict,
        413 => ErrorCode::PayloadTooLarge,
        426 => ErrorCode::ProtocolUnsupported,
        429 => ErrorCode::RateLimited,
        502..=504 => ErrorCode::Unavailable,
        _ => ErrorCode::Internal,
    };
    ApiFailure {
        status: status.as_u16(),
        ..ApiFailure::new(code, format!("HTTP {}", status.as_u16()))
    }
}

enum TransportClass {
    Timeout,
    Unreachable,
    TlsUntrusted(Option<Box<ServerCertInfo>>),
    PinChanged {
        expected: String,
        info: Option<Box<ServerCertInfo>>,
    },
    Cancelled,
}

fn stored_pin_for(pins: &BTreeMap<String, String>, address: &str) -> Option<String> {
    let origin = cert_pin::canonical_origin(address).ok()?;
    pins.get(&origin)
        .and_then(|p| cert_pin::normalize_sha256(p))
}

async fn probe_info_opt(address: &str, cancel: &CancellationToken) -> Option<Box<ServerCertInfo>> {
    cert_pin::probe_server_cert(address, cancel)
        .await
        .ok()
        .map(Box::new)
}

/// Pure type-based classification of transport errors. Never parses display
/// strings: uses `ApiFailure` fields/codes/reasons, `reqwest` error flags and
/// rustls `Error` types in the source chain, plus a TLS leaf probe only when
/// `ApiFailure::network` collapsed the original error into `Network/None`.
async fn classify_transport(
    address: &str,
    pins: &BTreeMap<String, String>,
    error: &anyhow::Error,
    cancel: &CancellationToken,
) -> TransportClass {
    if cancel.is_cancelled() {
        return TransportClass::Cancelled;
    }
    let pin = stored_pin_for(pins, address);
    let api_failure = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ApiFailure>());
    if let Some(f) = api_failure {
        if api_is_timeout(f) {
            return TransportClass::Timeout;
        }
        if api_is_pin_changed(f) {
            let expected = pin.unwrap_or_default();
            return TransportClass::PinChanged {
                expected,
                info: probe_info_opt(address, cancel).await,
            };
        }
        if f.code != ErrorCode::Network {
            return TransportClass::Unreachable;
        }
    } else if let Some(req_kind) = cert_pin::classify_reqwest_failure(error) {
        match req_kind {
            ReqwestFailure::Timeout => return TransportClass::Timeout,
            ReqwestFailure::Certificate => {
                return match pin {
                    Some(expected) => TransportClass::PinChanged {
                        expected,
                        info: probe_info_opt(address, cancel).await,
                    },
                    None => TransportClass::TlsUntrusted(probe_info_opt(address, cancel).await),
                };
            }
            // `req.is_connect()` also covers TLS handshake failures on some
            // clients: fall through to a direct TLS leaf probe to separate
            // TlsUntrusted / PinChanged from genuine TCP failure.
            ReqwestFailure::Connect(_) => {}
        }
    }

    // Ambiguous `ApiFailure { code: Network, reason: None }` (or non-typed reqwest
    // error): probe TLS once. A completed TLS handshake proves TCP/TLS is up.
    match cert_pin::probe_server_cert(address, cancel).await {
        Ok(info) => {
            if let Some(expected) = pin {
                if !info.matches_pin(&expected) {
                    return TransportClass::PinChanged {
                        expected,
                        info: Some(Box::new(info)),
                    };
                }
                return TransportClass::Unreachable;
            }
            if !info.trusted_by_system {
                TransportClass::TlsUntrusted(Some(Box::new(info)))
            } else {
                TransportClass::Unreachable
            }
        }
        Err(CertProbeError::Timeout) => TransportClass::Timeout,
        Err(CertProbeError::Connect(_)) => TransportClass::Unreachable,
        Err(CertProbeError::InvalidAddress) => TransportClass::Unreachable,
        Err(CertProbeError::Cancelled) => TransportClass::Cancelled,
        Err(CertProbeError::Handshake(_)) | Err(CertProbeError::CertificateParse) => {
            TransportClass::Unreachable
        }
    }
}

fn login_from_transport(class: TransportClass) -> LoginError {
    match class {
        TransportClass::Timeout => LoginError::Timeout,
        TransportClass::Unreachable => LoginError::Unreachable,
        TransportClass::TlsUntrusted(info) => LoginError::TlsUntrusted { info },
        TransportClass::PinChanged { expected, info } => LoginError::PinChanged { expected, info },
        TransportClass::Cancelled => LoginError::Cancelled,
    }
}

fn restore_from_transport(class: TransportClass) -> RestoreError {
    match class {
        TransportClass::Timeout | TransportClass::Unreachable => RestoreError::Unreachable,
        TransportClass::TlsUntrusted(info) => RestoreError::TlsUntrusted { info },
        TransportClass::PinChanged { expected, info } => {
            RestoreError::PinChanged { expected, info }
        }
        TransportClass::Cancelled => RestoreError::Cancelled,
    }
}

/// Non-network `ApiFailure` from `login()` -> immediate typed `LoginError`
/// (wrong password to password field, other server failures to `Api`).
fn non_network_login_error(error: &anyhow::Error) -> Option<LoginError> {
    let f = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ApiFailure>())?;
    if f.code == ErrorCode::Network {
        return None;
    }
    if api_is_bad_credentials(f) {
        return Some(LoginError::CredentialsRejected);
    }
    if api_is_timeout(f) {
        return Some(LoginError::Timeout);
    }
    Some(LoginError::Api(f.clone()))
}

fn non_network_restore_error(error: &anyhow::Error) -> Option<RestoreError> {
    let f = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<ApiFailure>())?;
    if f.code == ErrorCode::Network {
        return None;
    }
    if retires_session(error) {
        return Some(RestoreError::Rejected { status: f.status });
    }
    if f.code.retryable() || f.code == ErrorCode::Unavailable || f.status >= 500 {
        return Some(RestoreError::Unreachable);
    }
    Some(RestoreError::ServerError { status: f.status })
}

/// Register this installation if needed, sign in, and fetch the device list.
///
/// Pre-checks any saved pin for the canonical origin before DEVICE_INIT or
/// `/auth/login` so a changed certificate never receives credentials.
pub async fn login(
    address: &str,
    username: &str,
    password: &str,
    data_dir: Option<PathBuf>,
    pins: BTreeMap<String, String>,
    secrets: Arc<dyn SecretStore>,
    cancel: CancellationToken,
    stage_tx: Option<watch::Sender<AuthStage>>,
) -> std::result::Result<LoginResult, LoginError> {
    if cancel.is_cancelled() {
        return Err(LoginError::Cancelled);
    }
    // Pure parse validation first (https only, no userinfo, non-empty host).
    ServerConfig::new(address, None, None).map_err(|_| LoginError::InvalidAddress)?;
    let trimmed_user = username.trim();
    if trimmed_user.is_empty()
        || trimmed_user.chars().any(char::is_control)
        || trimmed_user.len() > 128
    {
        return Err(LoginError::InvalidUsername);
    }
    if password.is_empty() || password.len() > 1024 {
        return Err(LoginError::InvalidPassword);
    }
    let creds =
        Credentials::new(username, password.to_owned()).map_err(|_| LoginError::InvalidUsername)?;
    report_stage(&stage_tx, AuthStage::Connecting);
    let server = server_config(address, &pins)
        .await
        .map_err(|_| LoginError::InvalidAddress)?;
    let base = server.origin().to_owned();

    // Pin pre-check: never send credentials when the certificate changed.
    if let Some(expected_pin) = stored_pin_for(&pins, &base) {
        match cert_pin::probe_server_cert(address, &cancel).await {
            Ok(info) if info.matches_pin(&expected_pin) => {}
            Ok(info) => {
                return Err(LoginError::PinChanged {
                    expected: expected_pin,
                    info: Some(Box::new(info)),
                });
            }
            Err(CertProbeError::Cancelled) => return Err(LoginError::Cancelled),
            Err(CertProbeError::InvalidAddress) => return Err(LoginError::InvalidAddress),
            Err(CertProbeError::Timeout) => return Err(LoginError::Timeout),
            Err(CertProbeError::Connect(_)) => return Err(LoginError::Unreachable),
            Err(CertProbeError::Handshake(_)) | Err(CertProbeError::CertificateParse) => {
                return Err(LoginError::Unreachable);
            }
        }
    }

    let (mut identity, flags) =
        SavedIdentity::load_or_create_with(secrets.as_ref(), data_dir.as_deref())
            .map_err(|e| LoginError::Local(format!("{e:#}")))?;
    if flags.key_regenerated {
        // Old token is bound to the previous device_id and key: invalidate it.
        let _ = secrets.delete(SESSION_TOKEN_ENTRY);
    }
    let security_fallback = flags.fallback_plaintext;
    let work = async {
        let registration_stale = identity.device_id.is_empty() || identity.server != base;
        if registration_stale {
            if cancel.is_cancelled() {
                return Err(LoginError::Cancelled);
            }
            report_stage(&stage_tx, AuthStage::RegisteringDevice);
            let key = identity
                .key_with(secrets.as_ref())
                .map_err(|e| LoginError::Local(format!("{e:#}")))?;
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
            let body =
                serde_json::to_vec(&request).map_err(|e| LoginError::Local(format!("{e:#}")))?;
            let tls_config = server
                .tls(true)
                .map_err(|e| LoginError::Local(format!("{e:#}")))?;
            let client = farwing_net::tls::http_client()
                .tls_backend_preconfigured((*tls_config).clone())
                .user_agent(USER_AGENT)
                .https_only(true)
                .http1_only()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| LoginError::Local(format!("{e:#}")))?;
            let response = farwing_net::http::send(
                &client,
                Method::POST,
                server.url(api::path::DEVICE_INIT),
                base_headers(),
                Some((body.into(), "application/json")),
                Duration::from_secs(30),
            )
            .await
            .map_err(anyhow::Error::from);
            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    return Err(login_from_transport(
                        classify_transport(&base, &pins, &error, &cancel).await,
                    ));
                }
            };
            if !response.status.is_success() {
                return Err(LoginError::Api(api_failure_from_response(
                    response.status,
                    &response.body,
                )));
            }
            let response: api::DeviceInitResponse = serde_json::from_slice(&response.body)
                .map_err(|e| LoginError::Local(format!("{e:#}")))?;
            farwing_client_core::session::signal::identity::check_key(
                &response.device_id,
                &key.public_key(),
            )
            .map_err(|e| LoginError::Local(format!("{e:#}")))?;
            if cancel.is_cancelled() {
                return Err(LoginError::Cancelled);
            }
            identity.device_id = response.device_id;
            identity.server = base.clone();
            if let Some(dir) = &data_dir {
                save_identity(&dir.join("identity.json"), &identity)
                    .map_err(|e| LoginError::Local(format!("{e:#}")))?;
            }
        }

        report_stage(&stage_tx, AuthStage::VerifyingAccount);
        let mut api = ServerApi::for_identity(
            &server,
            identity
                .client_with(secrets.as_ref())
                .map_err(|e| LoginError::Local(format!("{e:#}")))?,
        )
        .map_err(|e| LoginError::Local(format!("{e:#}")))?;
        let access_token = match api.login(&creds.username, password).await {
            Ok(resp) => resp.access_token,
            Err(error) => {
                if let Some(mapped) = non_network_login_error(&error) {
                    return Err(mapped);
                }
                return Err(login_from_transport(
                    classify_transport(&base, &pins, &error, &cancel).await,
                ));
            }
        };
        if cancel.is_cancelled() {
            return Err(LoginError::Cancelled);
        }
        api.set_access_token(Some(&access_token))
            .map_err(|e| LoginError::Local(format!("{e:#}")))?;
        report_stage(&stage_tx, AuthStage::LoadingDevices);
        let devices = match api.list_devices().await {
            Ok(list) => device_rows(list),
            Err(error) => {
                if let Some(mapped) = non_network_login_error(&error) {
                    return Err(mapped);
                }
                return Err(login_from_transport(
                    classify_transport(&base, &pins, &error, &cancel).await,
                ));
            }
        };
        Ok(LoginResult {
            devices,
            server: base.clone(),
            access_token,
            security_fallback,
        })
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(LoginError::Cancelled),
        result = work => result,
    }
}

pub(crate) async fn list_devices(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    pins: BTreeMap<String, String>,
    secrets: Arc<dyn SecretStore>,
    cancel: CancellationToken,
) -> std::result::Result<Vec<DeviceRow>, ListError> {
    if token.trim().is_empty() {
        return Err(ListError::AuthExpired { status: 401 });
    }
    let api = match tokio::select! {
        _ = cancel.cancelled() => return Err(ListError::Failed),
        r = account_with(&server, token, data_dir.as_deref(), &pins, secrets.as_ref()) => r,
    } {
        Ok(api) => api,
        Err(error) => {
            if retires_session(&error) {
                return Err(ListError::AuthExpired {
                    status: api_status_of(&error),
                });
            }
            return Err(ListError::Failed);
        }
    };
    match tokio::select! {
        _ = cancel.cancelled() => return Err(ListError::Failed),
        r = api.list_devices() => r,
    } {
        Ok(list) => Ok(device_rows(list)),
        Err(error) => {
            if retires_session(&error) {
                Err(ListError::AuthExpired {
                    status: api_status_of(&error),
                })
            } else {
                Err(ListError::Failed)
            }
        }
    }
}

/// Best-effort server logout with an outer time budget (`ServerApi::logout`
/// itself carries a fixed 30s request timeout). Returns `true` when the server
/// confirmed logout (or reported the token already unauthorized).
pub(crate) async fn logout_best_effort(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    pins: BTreeMap<String, String>,
    secrets: Arc<dyn SecretStore>,
    budget: Duration,
) -> bool {
    if token.trim().is_empty() || server.trim().is_empty() {
        return false;
    }
    let call = async {
        let api = account_with(&server, token, data_dir.as_deref(), &pins, secrets.as_ref())
            .await
            .ok()?;
        match api.logout().await {
            Ok(()) => Some(true),
            Err(error) => Some(retires_session(&error)),
        }
    };
    matches!(tokio::time::timeout(budget, call).await, Ok(Some(true)))
}

/// Sign in again with a saved token: the server's `/me` proves the token
/// still belongs to this device and account, then the device list follows.
/// Local parameter/token errors are never misreported as `Unreachable`.
pub async fn restore(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    pins: BTreeMap<String, String>,
    secrets: Arc<dyn SecretStore>,
    cancel: CancellationToken,
    stage_tx: Option<watch::Sender<AuthStage>>,
) -> std::result::Result<Vec<DeviceRow>, RestoreError> {
    if token.trim().is_empty() {
        return Err(RestoreError::InvalidSession);
    }
    if cancel.is_cancelled() {
        return Err(RestoreError::Cancelled);
    }
    ServerConfig::new(server, None, None).map_err(|_| RestoreError::LocalConfig)?;
    report_stage(&stage_tx, AuthStage::Restoring);
    let config = server_config(server, &pins)
        .await
        .map_err(|_| RestoreError::LocalConfig)?;
    let origin = config.origin().to_owned();

    // Do not send the bearer token to an origin whose certificate changed.
    if let Some(expected_pin) = stored_pin_for(&pins, &origin) {
        match cert_pin::probe_server_cert(&origin, &cancel).await {
            Ok(info) if info.matches_pin(&expected_pin) => {}
            Ok(info) => {
                return Err(RestoreError::PinChanged {
                    expected: expected_pin,
                    info: Some(Box::new(info)),
                });
            }
            Err(CertProbeError::Cancelled) => return Err(RestoreError::Cancelled),
            Err(CertProbeError::InvalidAddress) => return Err(RestoreError::LocalConfig),
            Err(CertProbeError::Timeout) => return Err(RestoreError::Unreachable),
            Err(CertProbeError::Connect(_)) => return Err(RestoreError::Unreachable),
            Err(CertProbeError::Handshake(_)) | Err(CertProbeError::CertificateParse) => {
                return Err(RestoreError::Unreachable);
            }
        }
    }

    let (identity, flags) =
        SavedIdentity::load_or_create_with(secrets.as_ref(), data_dir.as_deref())
            .map_err(|_| RestoreError::LocalConfig)?;
    if flags.key_regenerated || identity.device_id.is_empty() {
        return Err(RestoreError::InvalidSession);
    }
    let api = authenticated(&config, &identity, token, secrets.as_ref())
        .map_err(|_| RestoreError::InvalidSession)?;

    let work = async {
        match api.me().await {
            Ok(_) => {}
            Err(error) => {
                if let Some(mapped) = non_network_restore_error(&error) {
                    return Err(mapped);
                }
                return Err(restore_from_transport(
                    classify_transport(&origin, &pins, &error, &cancel).await,
                ));
            }
        }
        match api.list_devices().await {
            Ok(list) => Ok(device_rows(list)),
            Err(error) => {
                if let Some(mapped) = non_network_restore_error(&error) {
                    return Err(mapped);
                }
                Err(restore_from_transport(
                    classify_transport(&origin, &pins, &error, &cancel).await,
                ))
            }
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => Err(RestoreError::Cancelled),
        result = work => result,
    }
}

async fn keep_online(
    api: &ServerApi,
    online: &AtomicBool,
    retry: &mut Duration,
    cancel: &CancellationToken,
) -> Result<()> {
    let ticket = api.presence_ticket().await?;
    *retry = Duration::from_millis(u64::from(ticket.retry_delay_ms).max(1000));
    let mut signal =
        SignalSession::connect(ticket, SignalRole::Presence, cancel, None, async |_| {
            Ok(api.server().clone())
        })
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
    tokio::select! {
        _ = cancel.cancelled() => Ok(()),
        result = presence::run_account(&mut signal, observe) => result,
    }
}

/// Keep the device's presence link alive. Stops and reports `AuthExpired` on
/// 401/403 or retired account/device errors instead of retrying them forever.
/// Transient network failures keep a bounded exponential backoff and remain
/// cancellable via `cancel`.
pub async fn presence_loop(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    online: Arc<AtomicBool>,
    pins: BTreeMap<String, String>,
    secrets: Arc<dyn SecretStore>,
    status_tx: watch::Sender<PresenceStatus>,
    cancel: CancellationToken,
) {
    let mut retry = Duration::from_secs(5);
    while !cancel.is_cancelled() {
        online.store(false, Ordering::Relaxed);
        let _ = status_tx.send(PresenceStatus::Connecting);
        let attempt = async {
            let api = account_with(
                &server,
                &token,
                data_dir.as_deref(),
                &pins,
                secrets.as_ref(),
            )
            .await?;
            match keep_online(&api, &online, &mut retry, &cancel).await {
                Ok(()) => Ok(()),
                Err(error) => {
                    // A revoked presence socket may also mean a retired token;
                    // check `/me` once to distinguish before retiring locally.
                    let kicked_revoked = error
                        .downcast_ref::<SignalFailure>()
                        .is_some_and(|sf| matches!(sf, SignalFailure::Kicked(why) if why == farwing_protocol::realtime::reason::REVOKED));
                    if kicked_revoked
                        && let Err(me_err) = api.me().await
                        && retires_session(&me_err)
                    {
                        return Err(me_err);
                    }
                    Err(error)
                }
            }
        };
        let outcome = tokio::select! {
            _ = cancel.cancelled() => None,
            result = attempt => Some(result),
        };
        online.store(false, Ordering::Relaxed);
        let Some(result) = outcome else {
            break;
        };
        match result {
            Ok(()) => {
                retry = Duration::from_secs(5);
            }
            Err(error) => {
                if retires_session(&error) {
                    let _ = status_tx.send(PresenceStatus::AuthExpired);
                    return;
                }
                log::warn!("presence failed: {error:#}");
                retry = (retry * 2).min(Duration::from_secs(30));
            }
        }
        let _ = status_tx.send(PresenceStatus::Offline);
        tokio::select! {
            _ = cancel.cancelled() => break,
            _ = tokio::time::sleep(retry) => {}
        }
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

#[cfg(test)]
mod keystore_pin_tests {
    use super::*;
    use crate::secret_store::FakeSecretStore;

    fn sample_saved(key: &str, keyring: bool) -> SavedIdentity {
        SavedIdentity {
            client_id: uuid::Uuid::new_v4().to_string(),
            key: key.to_owned(),
            keyring,
            device_id: "a1b2c3d4e5f6g7h8".to_owned(),
            server: "https://old.example:8443".to_owned(),
        }
    }

    #[test]
    fn corrupt_identity_rebuild_also_deletes_stale_token_atomically() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        let (mut original, _) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        original.device_id = "dev-corrupt-case".into();
        original.server = "https://old.example:8443".into();
        save_identity(&dir.path().join("identity.json"), &original).unwrap();
        store.insert(SESSION_TOKEN_ENTRY, "orphan-token-with-corrupt-identity");

        std::fs::write(dir.path().join("identity.json"), b"{ not valid json").unwrap();
        let (rebuilt, flags) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(flags.key_regenerated);
        assert!(rebuilt.device_id.is_empty() && rebuilt.server.is_empty());
        assert_eq!(store.peek(SESSION_TOKEN_ENTRY), None);
    }

    #[test]
    fn account_identity_load_is_read_only_and_never_wipes_token() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        // No identity.json yet: must not create one or touch token.
        store.insert(SESSION_TOKEN_ENTRY, "keep-me-token");
        assert!(SavedIdentity::load_for_account(Some(dir.path()), &store).is_none());
        assert!(!dir.path().join("identity.json").exists());
        assert_eq!(
            store.peek(SESSION_TOKEN_ENTRY).as_deref(),
            Some("keep-me-token")
        );

        let (mut original, _) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        original.device_id = "dev-readonly".into();
        original.server = "https://srv.example:8443".into();
        save_identity(&dir.path().join("identity.json"), &original).unwrap();
        store.insert(SESSION_TOKEN_ENTRY, "keep-me-token");
        assert!(SavedIdentity::load_for_account(Some(dir.path()), &store).is_some());

        // Device key wiped while background presence/list call runs: read-only
        // load must refuse WITHOUT regenerating identity or deleting token.
        store.remove(DEVICE_KEY_ENTRY);
        let before_bytes = std::fs::read(dir.path().join("identity.json")).unwrap();
        assert!(SavedIdentity::load_for_account(Some(dir.path()), &store).is_none());
        assert_eq!(
            std::fs::read(dir.path().join("identity.json")).unwrap(),
            before_bytes
        );
        assert_eq!(
            store.peek(SESSION_TOKEN_ENTRY).as_deref(),
            Some("keep-me-token")
        );
        assert_eq!(store.peek(DEVICE_KEY_ENTRY), None);
    }

    #[tokio::test]
    async fn list_devices_with_lost_device_key_reports_auth_expired_without_side_effects() {
        let dir = prefs::tempdir::Dir::new();
        let store = std::sync::Arc::new(FakeSecretStore::new());
        let secrets: std::sync::Arc<dyn SecretStore> = store.clone();
        let (mut original, _) =
            SavedIdentity::load_or_create_with(store.as_ref(), Some(dir.path())).unwrap();
        original.device_id = "dev-lost-key".into();
        original.server = "https://127.0.0.1:1".into();
        save_identity(&dir.path().join("identity.json"), &original).unwrap();
        store.insert(SESSION_TOKEN_ENTRY, "still-present-token");
        store.remove(DEVICE_KEY_ENTRY);
        let before_bytes = std::fs::read(dir.path().join("identity.json")).unwrap();

        let err = list_devices(
            "https://127.0.0.1:1",
            "still-present-token",
            Some(dir.path().to_path_buf()),
            std::collections::BTreeMap::new(),
            secrets,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ListError::AuthExpired { status: 401 }));
        assert_eq!(
            std::fs::read(dir.path().join("identity.json")).unwrap(),
            before_bytes
        );
        assert_eq!(
            store.peek(SESSION_TOKEN_ENTRY).as_deref(),
            Some("still-present-token")
        );
        assert_eq!(store.peek(DEVICE_KEY_ENTRY), None);
    }

    #[test]
    fn missing_keystore_device_key_rebuilds_and_clears_device_id() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        let (mut original, flags0) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(original.keyring && !flags0.key_regenerated);
        let old_pub = original.key_with(&store).unwrap().public_key();
        original.device_id = "a1b2c3d4e5f6g7h8".into();
        original.server = "https://old.example:8443".into();
        save_identity(&dir.path().join("identity.json"), &original).unwrap();

        // Simulate backup restore: identity.json survives, Keystore key is gone,
        // while the old session token still sits in Keystore.
        store.insert(SESSION_TOKEN_ENTRY, "token-bound-to-old-device-key");
        store.remove(DEVICE_KEY_ENTRY);
        let (healed, flags) = SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(flags.key_regenerated, "must report key regeneration");
        assert_eq!(
            store.peek(SESSION_TOKEN_ENTRY),
            None,
            "key regeneration must synchronously delete stale token in the same step"
        );
        assert!(!flags.fallback_plaintext);
        assert!(healed.keyring && healed.key.is_empty());
        assert!(healed.device_id.is_empty() && healed.server.is_empty());
        let new_pub = healed.key_with(&store).unwrap().public_key();
        assert_ne!(new_pub, old_pub, "a new key pair must be generated");
        // Persisted on disk, not only in memory.
        let on_disk: SavedIdentity =
            serde_json::from_slice(&std::fs::read(dir.path().join("identity.json")).unwrap())
                .unwrap();
        assert!(on_disk.device_id.is_empty() && on_disk.server.is_empty() && on_disk.keyring);

        // Decryption failure (`get` Err) also self-heals instead of deadlocking.
        store
            .fail_get
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (healed2, flags2) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(flags2.key_regenerated);
        store
            .fail_get
            .store(false, std::sync::atomic::Ordering::Relaxed);
        assert_ne!(healed2.key_with(&store).unwrap().public_key(), new_pub);
    }

    #[test]
    fn keystore_write_failure_falls_back_to_plaintext_and_reports_flag() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        store
            .fail_set
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (identity, flags) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(!identity.keyring && !identity.key.is_empty());
        assert!(flags.fallback_plaintext && !flags.key_regenerated);
        let pk = identity.key_with(&store).unwrap().public_key();
        assert!(!pk.is_empty());

        // Existing keyring identity whose `set` fails on regeneration also falls back.
        store
            .fail_set
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let dir2 = prefs::tempdir::Dir::new();
        let store2 = FakeSecretStore::new();
        let (mut saved, _) =
            SavedIdentity::load_or_create_with(&store2, Some(dir2.path())).unwrap();
        saved.device_id = "a1b2c3d4e5f6g7h8".into();
        saved.server = "https://s.example".into();
        save_identity(&dir2.path().join("identity.json"), &saved).unwrap();
        store2.remove(DEVICE_KEY_ENTRY);
        store2
            .fail_set
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (healed, flags2) =
            SavedIdentity::load_or_create_with(&store2, Some(dir2.path())).unwrap();
        assert!(!healed.keyring && healed.key.len() > 10);
        assert!(flags2.key_regenerated && flags2.fallback_plaintext);
        assert!(healed.device_id.is_empty());
        assert_eq!(
            healed.key_with(&store2).unwrap().seed(),
            decode_seed(&healed.key).unwrap()
        );
    }

    #[test]
    fn legacy_plaintext_key_migration_keeps_device_identity_but_corrupt_key_resets() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        let seed = DeviceKey::generate().seed();
        let legacy = sample_saved(&crypto::b64(&seed), false);
        save_identity(&dir.path().join("identity.json"), &legacy).unwrap();
        let (migrated, flags) =
            SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(migrated.keyring && migrated.key.is_empty());
        assert!(flags.migrated_to_keyring && !flags.key_regenerated);
        assert_eq!(
            migrated.device_id, legacy.device_id,
            "same key keeps device_id"
        );
        assert_eq!(migrated.key_with(&store).unwrap().seed(), seed);

        // Corrupt legacy key does not deadlock.
        let corrupt = sample_saved("!!!not-base64", false);
        save_identity(&dir.path().join("identity.json"), &corrupt).unwrap();
        let (fixed, flags2) = SavedIdentity::load_or_create_with(&store, Some(dir.path())).unwrap();
        assert!(flags2.key_regenerated && fixed.device_id.is_empty());
        assert!(!fixed.keyring || decode_seed(&store.peek(DEVICE_KEY_ENTRY).unwrap()).is_some());
        assert!(fixed.key_with(&store).is_ok());
    }

    #[test]
    fn reset_local_identity_rotates_seed_and_deletes_token_entry() {
        let dir = prefs::tempdir::Dir::new();
        let store = FakeSecretStore::new();
        let old_seed = DeviceKey::generate().seed();
        store.insert(DEVICE_KEY_ENTRY, &crypto::b64(&old_seed));
        store.insert(SESSION_TOKEN_ENTRY, "old-token");
        let old_identity = sample_saved("", true);
        save_identity(&dir.path().join("identity.json"), &old_identity).unwrap();
        reset_local_identity(Some(dir.path()), &store).unwrap();
        assert_eq!(store.peek(SESSION_TOKEN_ENTRY), None);
        assert_ne!(
            store.peek(DEVICE_KEY_ENTRY).unwrap(),
            crypto::b64(&old_seed)
        );
        let on_disk: SavedIdentity =
            serde_json::from_slice(&std::fs::read(dir.path().join("identity.json")).unwrap())
                .unwrap();
        assert_ne!(on_disk.client_id, old_identity.client_id);
        assert!(on_disk.device_id.is_empty() && on_disk.server.is_empty());
    }

    #[tokio::test]
    async fn server_config_uses_only_explicit_canonical_origin_pins() {
        let mut pins = BTreeMap::new();
        pins.insert("https://example.com:8443".to_owned(), "ab".repeat(32));
        let cfg = server_config("EXAMPLE.com:8443/some/path?q=1", &pins)
            .await
            .unwrap();
        assert_eq!(cfg.origin(), "https://example.com:8443");
        assert_eq!(
            cfg.pinned_fingerprint().as_deref(),
            Some("ab".repeat(32).as_str())
        );

        let unpinned = server_config("https://other.example:8443", &pins)
            .await
            .unwrap();
        assert_eq!(unpinned.pinned_fingerprint(), None);

        #[cfg(not(feature = "local-test-tls"))]
        {
            // Default build never silently pins loopback or any other cert.
            let loopback = server_config("https://127.0.0.1:18443", &BTreeMap::new())
                .await
                .unwrap();
            assert_eq!(loopback.pinned_fingerprint(), None);
            // Explicit user pin on loopback is honored from Preferences.
            pins.insert("https://127.0.0.1:18443".to_owned(), "cd".repeat(32));
            let explicit = server_config("127.0.0.1:18443", &pins).await.unwrap();
            assert_eq!(
                explicit.pinned_fingerprint().as_deref(),
                Some("cd".repeat(32).as_str())
            );
        }
    }
}
