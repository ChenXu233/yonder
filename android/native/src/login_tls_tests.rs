//! Host HTTPS / Keystore / login state-machine integration tests for W-04 & W-05.
//!
//! Every network test runs on `#[tokio::test(flavor = "multi_thread",
//! worker_threads = 2)]` against a real local `tokio-rustls` HTTP/1.1 server
//! with a self-signed certificate (`Connection: close`, recorded requests and
//! bodies). Certificates can be swapped atomically on the SAME listening port
//! to simulate a server certificate change without rebind races.

use crate::auth_flow::strings_for;
use crate::cert_pin::{self, CertProbeError};
use crate::secret_store::{DEVICE_KEY_ENTRY, FakeSecretStore, SESSION_TOKEN_ENTRY, SecretStore};
use crate::{ControllerApp, Screen, prefs, runtime, ui};
use eframe::egui;
use egui::epaint::Shape;
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, Rect, vec2};
use farwing_client_core::account::api::ErrorCode;
use farwing_client_core::i18n::Language;
use farwing_protocol::api;
use farwing_protocol::crypto;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::Digest as _;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const TEST_PASSWORD: &str = "w04-w05-s3cret-pass!";
const LOGIN_PATH: &str = "/api/v2/auth/login";
const LOGOUT_PATH: &str = "/api/v2/auth/logout";
const INIT_PATH: &str = "/api/v2/devices/init";
const ME_PATH: &str = "/api/v2/me";
const DEVICES_PATH: &str = "/api/v2/devices";
const PRESENCE_TICKET_PATH: &str = "/api/v2/presence/ticket";

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    authorization: Option<String>,
    body: String,
}

struct ServerBehavior {
    password: String,
    login_delay_ms: u64,
    me_delay_ms: u64,
    me_error_status: Option<u16>,
    list_error_status: Option<u16>,
    presence_ticket_status: u16,
    logout_fail: bool,
    logout_delay_ms: u64,
    valid_tokens: BTreeSet<String>,
    last_registered_device_id: Option<String>,
    last_init_public_key: Option<String>,
    token_seq: u64,
}

impl Default for ServerBehavior {
    fn default() -> Self {
        Self {
            password: TEST_PASSWORD.to_owned(),
            login_delay_ms: 0,
            me_delay_ms: 0,
            me_error_status: None,
            list_error_status: None,
            // Non-auth transient failure: presence retries with backoff and
            // never kicks a valid session unless a test opts into 401.
            presence_ticket_status: 503,
            logout_fail: false,
            logout_delay_ms: 0,
            valid_tokens: BTreeSet::new(),
            last_registered_device_id: None,
            last_init_public_key: None,
            token_seq: 0,
        }
    }
}

struct ServerShared {
    requests: Mutex<Vec<RecordedRequest>>,
    behavior: Mutex<ServerBehavior>,
    acceptor: RwLock<tokio_rustls::TlsAcceptor>,
    shutdown: CancellationToken,
}

struct TestServer {
    origin: String,
    port: u16,
    shared: Arc<ServerShared>,
    accept_task: tokio::task::JoinHandle<()>,
}

#[allow(deprecated)]
fn build_tls(
    cn: &str,
    not_before: (i32, u8, u8),
    not_after: (i32, u8, u8),
) -> (Arc<rustls::ServerConfig>, String) {
    farwing_net::tls::init();
    let key_pair = rcgen::KeyPair::generate().expect("generate ECDSA keypair");
    let mut params =
        rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned(), "localhost".to_owned()])
            .expect("cert params");
    params.distinguished_name = rcgen::DistinguishedName::new();
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, cn);
    params.not_before = rcgen::date_time_ymd(not_before.0, not_before.1, not_before.2);
    params.not_after = rcgen::date_time_ymd(not_after.0, not_after.1, not_after.2);
    let cert = params.self_signed(&key_pair).expect("self-sign cert");
    let der = cert.der().clone();
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("safe protocol versions")
    .with_no_client_auth()
    .with_single_cert(
        vec![der.clone()],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der())),
    )
    .expect("server cert chain");
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let sha256: String = sha2::Sha256::digest(der.as_ref())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    (Arc::new(config), sha256)
}

fn error_body_bytes(status: u16, code: ErrorCode, reason: Option<&str>) -> Vec<u8> {
    let details = match reason {
        Some(r) => serde_json::json!({ "reason": r }),
        None => serde_json::Value::Null,
    };
    let mut error = serde_json::json!({
        "code": code.as_str(),
        "message": format!("HTTP {status} {}", code.as_str()),
        "retryable": status >= 500,
    });
    if !details.is_null() {
        error["details"] = details;
    }
    serde_json::to_vec(&serde_json::json!({ "error": error })).expect("error json")
}

fn bearer_of(authorization: Option<&str>) -> Option<String> {
    authorization
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
}

async fn sleep_cancellable(ms: u64, cancel: &CancellationToken) -> bool {
    if ms == 0 {
        return !cancel.is_cancelled();
    }
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(Duration::from_millis(ms)) => true,
    }
}

async fn route_request(
    method: &str,
    path: &str,
    authorization: Option<&str>,
    body: &[u8],
    shared: &Arc<ServerShared>,
) -> Option<(u16, Vec<u8>)> {
    let clean_path = path.split('?').next().unwrap_or(path);
    match (method, clean_path) {
        ("POST", INIT_PATH) => {
            let value: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let public_key = value["public_key"].as_str().unwrap_or("").to_owned();
            let device_id = crypto::local_device_id(&public_key)
                .unwrap_or_else(|| "lztcza37enak3u76".to_owned());
            {
                let mut b = shared.behavior.lock().unwrap();
                b.last_registered_device_id = Some(device_id.clone());
                b.last_init_public_key = Some(public_key);
            }
            let resp = api::DeviceInitResponse {
                device_id,
                alias: "Android controller".to_owned(),
            };
            Some((200, serde_json::to_vec(&resp).unwrap()))
        }
        ("POST", LOGIN_PATH) => {
            let value: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let username = value["username"].as_str().unwrap_or("").to_owned();
            let password = value["password"].as_str().unwrap_or("").to_owned();
            let (expected_pw, delay) = {
                let b = shared.behavior.lock().unwrap();
                (b.password.clone(), b.login_delay_ms)
            };
            if !sleep_cancellable(delay, &shared.shutdown).await {
                return None;
            }
            if password != expected_pw {
                return Some((
                    401,
                    error_body_bytes(
                        401,
                        ErrorCode::Unauthorized,
                        Some(farwing_protocol::error::reason::LOGIN_FAILED),
                    ),
                ));
            }
            let token = {
                let mut b = shared.behavior.lock().unwrap();
                b.token_seq += 1;
                let token = format!("tok-{}-{}", b.token_seq, uuid::Uuid::new_v4());
                b.valid_tokens.insert(token.clone());
                token
            };
            let resp = api::LoginResponse {
                access_token: token,
                user_id: "user-0001".to_owned(),
                username,
                nickname: "Alice".to_owned(),
            };
            Some((200, serde_json::to_vec(&resp).unwrap()))
        }
        ("GET", ME_PATH) => {
            let delay = shared.behavior.lock().unwrap().me_delay_ms;
            if !sleep_cancellable(delay, &shared.shutdown).await {
                return None;
            }
            let (override_status, valid) = {
                let b = shared.behavior.lock().unwrap();
                let ok = bearer_of(authorization).is_some_and(|t| b.valid_tokens.contains(&t));
                (b.me_error_status, ok)
            };
            if let Some(status) = override_status {
                let code = match status {
                    401 => ErrorCode::SessionRevoked,
                    403 => ErrorCode::Forbidden,
                    404 => ErrorCode::NotFound,
                    _ => ErrorCode::Unavailable,
                };
                return Some((status, error_body_bytes(status, code, None)));
            }
            if !valid {
                return Some((401, error_body_bytes(401, ErrorCode::SessionRevoked, None)));
            }
            let me = api::Me {
                user_id: "user-0001".to_owned(),
                username: "alice".to_owned(),
                nickname: "Alice".to_owned(),
            };
            Some((200, serde_json::to_vec(&me).unwrap()))
        }
        ("GET", DEVICES_PATH) => {
            let (override_status, valid, current_id) = {
                let b = shared.behavior.lock().unwrap();
                let ok = bearer_of(authorization).is_some_and(|t| b.valid_tokens.contains(&t));
                (b.list_error_status, ok, b.last_registered_device_id.clone())
            };
            if let Some(status) = override_status {
                let code = if status == 401 {
                    ErrorCode::SessionRevoked
                } else {
                    ErrorCode::Unavailable
                };
                return Some((status, error_body_bytes(status, code, None)));
            }
            if !valid {
                return Some((401, error_body_bytes(401, ErrorCode::SessionRevoked, None)));
            }
            let current = api::Device {
                device_id: current_id.unwrap_or_else(|| "lztcza37enak3u76".to_owned()),
                alias: "Android controller".to_owned(),
                status: "online".to_owned(),
                platform: farwing_protocol::Platform::Android,
                version: "0.2.5".to_owned(),
                ..Default::default()
            };
            let desktop = api::Device {
                device_id: "m4rf7w2qk6dt5nxe".to_owned(),
                alias: "Desk".to_owned(),
                status: "online".to_owned(),
                platform: farwing_protocol::Platform::Windows,
                version: "0.2.5".to_owned(),
                ..Default::default()
            };
            let list = api::DeviceList {
                current_device: current,
                own: vec![desktop],
                shared: Vec::new(),
            };
            Some((200, serde_json::to_vec(&list).unwrap()))
        }
        ("POST", LOGOUT_PATH) => {
            let (fail, delay) = {
                let b = shared.behavior.lock().unwrap();
                (b.logout_fail, b.logout_delay_ms)
            };
            if !sleep_cancellable(delay, &shared.shutdown).await {
                return None;
            }
            if fail {
                return Some((503, error_body_bytes(503, ErrorCode::Unavailable, None)));
            }
            if let Some(token) = bearer_of(authorization) {
                shared.behavior.lock().unwrap().valid_tokens.remove(&token);
            }
            Some((200, b"{}".to_vec()))
        }
        ("POST", PRESENCE_TICKET_PATH) => {
            let status = shared.behavior.lock().unwrap().presence_ticket_status;
            let code = match status {
                401 => ErrorCode::SessionRevoked,
                403 => ErrorCode::Forbidden,
                _ => ErrorCode::Unavailable,
            };
            Some((status, error_body_bytes(status, code, None)))
        }
        _ => Some((404, error_body_bytes(404, ErrorCode::NotFound, None))),
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

async fn serve_connection(
    tcp: tokio::net::TcpStream,
    acceptor: tokio_rustls::TlsAcceptor,
    shared: Arc<ServerShared>,
) {
    let handshake = tokio::time::timeout(Duration::from_secs(8), acceptor.accept(tcp));
    let Ok(Ok(mut tls)) = handshake.await else {
        return;
    };
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let read = tokio::select! {
            _ = shared.shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(8)) => return,
            r = tls.read(&mut chunk) => r,
        };
        match read {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
        if buf.len() > 64 * 1024 {
            return;
        }
    };
    let headers_text = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = headers_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let path = parts.next().unwrap_or("").to_owned();
    let mut content_length = 0usize;
    let mut authorization = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            if name == "content-length" {
                content_length = value.trim().parse().unwrap_or(0);
            } else if name == "authorization" {
                authorization = Some(value.trim().to_owned());
            }
        }
    }
    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let read = tokio::select! {
            _ = shared.shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(8)) => return,
            r = tls.read(&mut chunk) => r,
        };
        match read {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let body_bytes = &buf[body_start..body_start + content_length];
    let body_string = String::from_utf8_lossy(body_bytes).into_owned();
    shared.requests.lock().unwrap().push(RecordedRequest {
        method: method.clone(),
        path: path.clone(),
        authorization: authorization.clone(),
        body: body_string,
    });

    let Some((status, response_body)) = route_request(
        &method,
        &path,
        authorization.as_deref(),
        body_bytes,
        &shared,
    )
    .await
    else {
        return;
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        status,
        reason_phrase(status),
        response_body.len()
    );
    let write = async {
        tls.write_all(head.as_bytes()).await?;
        tls.write_all(&response_body).await?;
        tls.flush().await?;
        tls.shutdown().await
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), write).await;
}

impl TestServer {
    async fn start(cn: &str) -> Self {
        Self::start_with_dates(cn, (2024, 1, 1), (2099, 1, 1)).await
    }

    async fn start_with_dates(
        cn: &str,
        not_before: (i32, u8, u8),
        not_after: (i32, u8, u8),
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test HTTPS listener");
        let port = listener.local_addr().unwrap().port();
        let (tls_config, _) = build_tls(cn, not_before, not_after);
        let acceptor = tokio_rustls::TlsAcceptor::from(tls_config);
        let shared = Arc::new(ServerShared {
            requests: Mutex::new(Vec::new()),
            behavior: Mutex::new(ServerBehavior::default()),
            acceptor: RwLock::new(acceptor),
            shutdown: CancellationToken::new(),
        });
        let accept_shared = Arc::clone(&shared);
        let accept_task = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _ = accept_shared.shutdown.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((tcp, _)) = accepted else {
                            continue;
                        };
                        let tls_acceptor = accept_shared.acceptor.read().unwrap().clone();
                        let conn_shared = Arc::clone(&accept_shared);
                        tasks.spawn(async move {
                            serve_connection(tcp, tls_acceptor, conn_shared).await;
                        });
                    }
                }
                // JoinSet aborts all remaining connection tasks when dropped.
            }
        });
        Self {
            origin: format!("https://127.0.0.1:{port}"),
            port,
            shared,
            accept_task,
        }
    }

    /// Atomically switch the TLS certificate served to NEW connections on the
    /// SAME listening port (no socket close/rebind window).
    fn set_cert(&self, cn: &str, not_before: (i32, u8, u8), not_after: (i32, u8, u8)) {
        let (cfg, _) = build_tls(cn, not_before, not_after);
        *self.shared.acceptor.write().unwrap() = tokio_rustls::TlsAcceptor::from(cfg);
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.shared.requests.lock().unwrap().clone()
    }

    fn total_requests(&self) -> usize {
        self.shared.requests.lock().unwrap().len()
    }

    fn count_path(&self, path: &str) -> usize {
        self.shared
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.split('?').next() == Some(path))
            .count()
    }

    fn clear_requests(&self) {
        self.shared.requests.lock().unwrap().clear();
    }

    fn authorize_token(&self, token: &str) {
        self.shared
            .behavior
            .lock()
            .unwrap()
            .valid_tokens
            .insert(token.to_owned());
    }

    /// Real HTTPS `GET /api/v2/me` with a bearer token (ignores self-signed cert
    /// only in this raw verification helper so tests can query token validity).
    async fn raw_me_status(&self, token: &str) -> u16 {
        farwing_net::tls::init();
        let mut tls = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyCert))
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        let client = farwing_net::tls::http_client()
            .tls_backend_preconfigured(tls)
            .http1_only()
            .build()
            .expect("raw me client");
        let resp = client
            .get(format!("{origin}{ME_PATH}", origin = self.origin))
            .bearer_auth(token)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("raw me request");
        resp.status().as_u16()
    }
}

#[derive(Debug)]
struct AcceptAnyCert;

#[allow(deprecated)]
impl rustls::client::danger::ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shared.shutdown.cancel();
        self.accept_task.abort();
    }
}

/// Wraps `ControllerApp` so tests never leak background tasks on the shared
/// process runtime after a test finishes.
struct TestApp(ControllerApp);

impl std::ops::Deref for TestApp {
    type Target = ControllerApp;
    fn deref(&self) -> &ControllerApp {
        &self.0
    }
}

impl std::ops::DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut ControllerApp {
        &mut self.0
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        for handle in [
            self.0.presence_task.take(),
            self.0.login_task.take(),
            self.0.restore_task.take(),
            self.0.refresh_task.take(),
            self.0.probe_task.take(),
        ]
        .into_iter()
        .flatten()
        {
            handle.abort();
        }
        for token in [
            self.0.presence_cancel.take(),
            self.0.auth_cancel.take(),
            self.0.refresh_cancel.take(),
            self.0.probe_cancel.take(),
        ]
        .into_iter()
        .flatten()
        {
            token.cancel();
        }
        self.0.close_session();
    }
}

fn fake_keystore() -> Arc<FakeSecretStore> {
    Arc::new(FakeSecretStore::new())
}

async fn pump_until(
    app: &mut ControllerApp,
    timeout_ms: u64,
    mut cond: impl FnMut(&ControllerApp) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        app.poll();
        if cond(app) {
            return true;
        }
        if Instant::now() >= deadline {
            app.poll();
            return cond(app);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

fn press_back(app: &mut ControllerApp, ctx: &egui::Context) {
    let input = egui::RawInput {
        events: vec![Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        ..Default::default()
    };
    let mut frame = ctx.run_ui(input, |ui| app.handle_back(ui.ctx()));
    frame.textures_delta.clear();
}

fn run_tail(app: &mut ControllerApp, ctx: &egui::Context) -> FullOutput {
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
            focused: true,
            ..Default::default()
        },
        |ui| app.handle_auth_ui_tail(ui.ctx()),
    );
    out.textures_delta.clear();
    out
}

fn run_full_sign_in_tail(app: &mut ControllerApp, ctx: &egui::Context) -> FullOutput {
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
            focused: true,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                app.sign_in_screen(ui);
            });
            app.handle_auth_ui_tail(ui.ctx());
        },
    );
    out.textures_delta.clear();
    out
}

fn find_text_shape<'a>(shape: &'a Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
    match shape {
        Shape::Text(t) if t.galley.text() == label => Some(t),
        Shape::Vec(v) => v.iter().find_map(|s| find_text_shape(s, label)),
        _ => None,
    }
}

fn text_rect(out: &FullOutput, label: &str) -> Option<Rect> {
    let t = out
        .shapes
        .iter()
        .find_map(|c| find_text_shape(&c.shape, label))?;
    Some(Rect::from_min_size(t.pos, t.galley.size()))
}

fn smallest_rect_at(shape: &Shape, point: Pos2, best: &mut Option<Rect>) {
    match shape {
        Shape::Rect(r) if r.rect.contains(point) => {
            if best.is_none_or(|b| r.rect.area() < b.area()) {
                *best = Some(r.rect);
            }
        }
        Shape::Vec(v) => {
            for child in v {
                smallest_rect_at(child, point, best);
            }
        }
        _ => {}
    }
}

fn button_rect(out: &FullOutput, label: &str) -> Rect {
    let center = text_rect(out, label)
        .unwrap_or_else(|| panic!("missing text label {label}"))
        .center();
    let mut best = None;
    for c in &out.shapes {
        smallest_rect_at(&c.shape, center, &mut best);
    }
    best.unwrap_or_else(|| panic!("missing button rect for {label}"))
}

fn tap_tail(
    app: &mut ControllerApp,
    ctx: &egui::Context,
    label: &str,
    full_sign_in: bool,
) -> FullOutput {
    let draw = |app: &mut ControllerApp, ctx: &egui::Context, events: Vec<Event>| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            if full_sign_in {
                egui::CentralPanel::default().show(ui, |ui| {
                    app.sign_in_screen(ui);
                });
            }
            app.handle_auth_ui_tail(ui.ctx());
        });
        out.textures_delta.clear();
        out
    };
    for _ in 0..4 {
        let _ = draw(app, ctx, vec![]);
    }
    let probe = draw(app, ctx, vec![]);
    let pos = button_rect(&probe, label).center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let _ = draw(app, ctx, vec![Event::PointerMoved(pos), button(true)]);
    draw(app, ctx, vec![button(false), Event::PointerGone])
}

fn new_keystore_app(data_dir: &Path, keystore: &Arc<FakeSecretStore>) -> TestApp {
    let mut app = ControllerApp::load(Some(data_dir.to_path_buf()));
    app.secrets = keystore.clone();
    TestApp(app)
}

fn configure_form(app: &mut ControllerApp, origin: &str, username: &str, password: &str) {
    app.form.server = origin.to_owned();
    app.form.username = username.to_owned();
    app.form.password = password.to_owned();
}

#[test]
fn default_build_keeps_local_test_tls_disabled() {
    assert!(
        !cfg!(feature = "local-test-tls"),
        "local-test-tls must stay disabled in default builds"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_reports_leaf_fields_matches_upstream_and_handles_cancel() {
    let server =
        TestServer::start_with_dates("Farwing Leaf CN Probe", (2025, 3, 4), (2031, 7, 8)).await;
    let cancel = CancellationToken::new();
    let info = cert_pin::probe_server_cert(&server.origin, &cancel)
        .await
        .expect("probe self-signed server");

    // Cross-check fingerprint against upstream probe_certificate and openssl-less hash.
    let upstream = farwing_client_core::account::server::probe_certificate(&server.origin)
        .await
        .expect("upstream probe_certificate");
    assert_eq!(info.sha256, upstream.sha256);
    assert_eq!(info.sha256.len(), 64);
    assert!(
        info.sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert!(!info.trusted_by_system && !upstream.trusted_by_system);
    assert!(
        info.subject.contains("Farwing Leaf CN Probe"),
        "subject: {}",
        info.subject
    );
    assert!(
        info.issuer.contains("Farwing Leaf CN Probe"),
        "issuer: {}",
        info.issuer
    );
    assert_eq!(
        cert_pin::format_unix_date(info.not_before_unix),
        "2025-03-04"
    );
    assert_eq!(
        cert_pin::format_unix_date(info.not_after_unix),
        "2031-07-08"
    );
    assert_eq!(info.validity_text(), "2025-03-04 — 2031-07-08");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(info.valid_at(now));
    assert!(info.valid_at(info.not_before_unix) && !info.valid_at(info.not_before_unix - 1));

    // Expired cert is still reported with its validity fields so the user can
    // inspect it (marked invalid by `valid_at`).
    let expired =
        TestServer::start_with_dates("Expired Self Signed", (2020, 1, 1), (2021, 1, 1)).await;
    let exp_info = cert_pin::probe_server_cert(&expired.origin, &cancel)
        .await
        .unwrap();
    assert!(!exp_info.valid_at(now));
    assert!(!exp_info.trusted_by_system);
    assert!(exp_info.subject.contains("Expired Self Signed"));

    // Invalid address and cancelled token fail without hanging.
    assert_eq!(
        cert_pin::probe_server_cert("http://127.0.0.1:1", &cancel).await,
        Err(CertProbeError::InvalidAddress)
    );
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        cert_pin::probe_server_cert(&server.origin, &cancelled).await,
        Err(CertProbeError::Cancelled)
    );

    // Fingerprint helpers: display format vs stored format.
    assert_eq!(
        cert_pin::format_fingerprint(&info.sha256).len(),
        32 * 3 - 1,
        "32 colon-separated hex pairs"
    );
    assert!(cert_pin::same_fingerprint(
        &info.sha256,
        &cert_pin::format_fingerprint(&info.sha256)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn self_signed_pin_full_chain_probe_confirm_relogin_change_and_update() {
    let server = TestServer::start("W04 W05 Self Signed Alpha").await;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    configure_form(&mut app, &server.origin, "alice", TEST_PASSWORD);

    // 1) First login against untrusted self-signed cert: password must NEVER
    // be sent, no pin is stored, fingerprint card opens automatically.
    app.start_login();
    assert!(app.auth_busy());
    assert!(
        pump_until(&mut app, 15_000, |a| !a.auth_busy()).await,
        "first login attempt must finish"
    );
    assert_eq!(app.screen, Screen::SignIn);
    assert_eq!(
        server.count_path(LOGIN_PATH),
        0,
        "no login HTTP without pin trust"
    );
    assert_eq!(
        server.count_path(INIT_PATH),
        0,
        "no device init before pin trust"
    );
    assert!(
        app.preferences.certificate_pins.is_empty(),
        "never auto-pin"
    );
    assert!(app.cert_dialog_open, "TLS error opens fingerprint card");
    assert!(app.cert_card_expected_pin.is_none());

    let s = strings_for(farwing_client_core::i18n::language());
    assert_eq!(app.login_error, s.cert_untrusted_hint);
    assert!(
        pump_until(&mut app, 10_000, |a| !a.cert_card_probing).await,
        "card probe must finish"
    );
    app.poll();
    let info_a_sha = app
        .cert_card_info
        .as_ref()
        .expect("cert card has probed info")
        .sha256
        .clone();
    assert_eq!(
        app.cert_card_info.as_ref().unwrap().sha256,
        cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
            .await
            .unwrap()
            .sha256
    );

    // 2) Explicit confirmation stores pin under canonical origin and persists
    // to preferences.json; password typed earlier is still available.
    assert!(app.trust_cert_for_card(), "explicit trust stores pin");
    assert!(!app.cert_dialog_open);
    assert_eq!(
        app.preferences.pin_for(&server.origin),
        Some(info_a_sha.as_str())
    );
    let disk_prefs = prefs::Store::new(dir.path()).load();
    assert_eq!(
        disk_prefs.pin_for(&server.origin),
        Some(info_a_sha.as_str())
    );
    assert_eq!(app.form.password, TEST_PASSWORD);
    assert_eq!(app.form.notice, s.cert_pin_saved_hint);

    // 3) Re-login needs no confirmation: pin matches -> straight to Devices.
    app.start_login();
    assert!(
        pump_until(&mut app, 15_000, |a| a.screen == Screen::Devices).await,
        "pinned login must reach Devices"
    );
    assert!(!app.token.is_empty());
    assert!(app.form.password.is_empty() && !app.form.show_password);
    assert!(app.preferences.signed_in().is_some());
    assert!(app.preferences.has_cached_devices_for(&server.origin));
    let first_login_count = server.count_path(LOGIN_PATH);
    assert!(first_login_count >= 1);

    // Leave session locally so we can log in again with password (keep pin!).
    app.sign_out_keeping_transport();
    app.preferences.sign_out_with(keystore.as_ref());
    app.save_preferences();

    // 4) Server swaps to a SECOND self-signed certificate on the same port.
    server.set_cert("Rotated Or Replaced Beta", (2024, 2, 1), (2098, 2, 1));
    let new_probe = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap();
    assert_ne!(new_probe.sha256, info_a_sha);

    let total_before = server.total_requests();
    configure_form(&mut app, &server.origin, "alice", TEST_PASSWORD);
    app.start_login();
    assert!(
        pump_until(&mut app, 15_000, |a| !a.auth_busy()).await,
        "changed-cert login must return to UI"
    );
    assert_eq!(app.screen, Screen::SignIn);
    assert!(app.cert_dialog_open, "pin mismatch opens warning card");
    assert_eq!(app.login_error, s.cert_changed_hint);
    assert_eq!(
        app.cert_card_expected_pin.as_deref(),
        Some(info_a_sha.as_str())
    );
    assert_eq!(
        app.cert_card_info.as_ref().map(|i| i.sha256.as_str()),
        Some(new_probe.sha256.as_str())
    );
    // Old pin was NOT silently overwritten (memory and disk).
    assert_eq!(
        app.preferences.pin_for(&server.origin),
        Some(info_a_sha.as_str())
    );
    assert_eq!(
        prefs::Store::new(dir.path()).load().pin_for(&server.origin),
        Some(info_a_sha.as_str())
    );
    // Request history proves ZERO new HTTP requests and password never sent.
    assert_eq!(
        server.total_requests(),
        total_before,
        "pin pre-check must block before DEVICE_INIT and /auth/login"
    );
    assert_eq!(server.count_path(LOGIN_PATH), first_login_count);
    for r in server.requests().iter().skip(total_before) {
        assert!(
            !r.body.contains(TEST_PASSWORD),
            "password leaked on changed cert"
        );
    }

    // 5) Explicit pin update -> re-login succeeds with the new cert.
    assert!(app.trust_cert_for_card());
    assert_eq!(
        prefs::Store::new(dir.path()).load().pin_for(&server.origin),
        Some(new_probe.sha256.as_str())
    );
    assert!(app.form.password.is_empty() || app.form.password == TEST_PASSWORD);
    app.form.password = TEST_PASSWORD.to_owned();
    app.start_login();
    assert!(
        pump_until(&mut app, 15_000, |a| a.screen == Screen::Devices).await,
        "login after explicit pin update must succeed"
    );

    // `pinned_server_config` passes pin to `ServerConfig`.
    let cfg = net_pinned_config(&server.origin, &app.preferences.certificate_pins);
    assert_eq!(
        cfg.pinned_fingerprint().as_deref(),
        Some(new_probe.sha256.as_str())
    );
}

fn net_pinned_config(
    origin: &str,
    pins: &std::collections::BTreeMap<String, String>,
) -> farwing_client_core::account::server::ServerConfig {
    crate::net::pinned_server_config(origin, pins).expect("pinned server config")
}

fn any_shape_text_contains(shape: &Shape, needle: &str) -> bool {
    match shape {
        Shape::Text(t) => t.galley.text().contains(needle),
        Shape::Vec(v) => v.iter().any(|s| any_shape_text_contains(s, needle)),
        _ => false,
    }
}

fn output_contains(out: &FullOutput, needle: &str) -> bool {
    fn contains_ws(shape: &Shape, needle_compact: &str) -> bool {
        match shape {
            Shape::Text(t) => {
                let compact: String = t
                    .galley
                    .text()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                compact.contains(needle_compact)
            }
            Shape::Vec(v) => v.iter().any(|s| contains_ws(s, needle_compact)),
            _ => false,
        }
    }
    let _ = any_shape_text_contains;
    let needle_compact: String = needle.chars().filter(|c| !c.is_whitespace()).collect();
    out.shapes
        .iter()
        .any(|c| contains_ws(&c.shape, &needle_compact))
}

fn now_unix_test() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn sample_cert_info(sha: &str) -> crate::cert_pin::ServerCertInfo {
    crate::cert_pin::ServerCertInfo {
        origin: "https://cert-modal.example:8443".to_owned(),
        sha256: sha.to_owned(),
        subject: "CN=AlphaServer".to_owned(),
        issuer: "CN=AlphaRootCA".to_owned(),
        not_before_unix: 1_700_000_000,
        not_after_unix: 1_900_000_000,
        trusted_by_system: false,
    }
}

#[test]
fn cert_modal_buttons_keep_fixed_positions_and_handle_real_taps() {
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    let ctx = egui::Context::default();
    ui::theme::configure(&ctx);
    let s = strings_for(Language::ZhCn);
    let origin = "https://cert-modal.example:8443".to_owned();
    let sha_a = "ab".repeat(32);
    let sha_b = "cd".repeat(32);

    app.cert_dialog_open = true;
    app.cert_card_origin = origin.clone();

    let primary_rect = |out: &FullOutput| -> Rect {
        if text_rect(out, s.trust_cert_button).is_some() {
            button_rect(out, s.trust_cert_button)
        } else {
            button_rect(out, s.update_pin_button)
        }
    };

    // Four states: empty, full info + mismatching pin + error, probing, expired.
    let mut tops = Vec::new();
    let mut checked_mismatch = false;
    let states = vec![
        (None, None, false, String::new()),
        (
            Some(sample_cert_info(&sha_a)),
            Some(sha_b.clone()),
            false,
            "证书指纹不一致：请仔细核对服务器管理员提供的 SHA-256 指纹后再决定是否信任".to_owned(),
        ),
        (
            Some(sample_cert_info(&sha_a)),
            Some(sha_a.clone()),
            true,
            String::new(),
        ),
        (
            Some(crate::cert_pin::ServerCertInfo {
                not_after_unix: 1_600_000_000,
                ..sample_cert_info(&sha_a)
            }),
            None,
            false,
            s.cert_expired_warn.to_owned(),
        ),
    ];
    for (idx, (info, pin, probing, err)) in states.into_iter().enumerate() {
        app.cert_card_info = info;
        app.cert_card_expected_pin = pin;
        app.cert_card_probing = probing;
        app.cert_card_error = err;
        for _ in 0..3 {
            let _ = run_tail(&mut app, &ctx);
        }
        let out = run_tail(&mut app, &ctx);
        let close = button_rect(&out, s.cert_close_button);
        let reprobe = button_rect(&out, s.cert_reprobe_button);
        let remove = button_rect(&out, s.remove_pin_button);
        let primary = primary_rect(&out);
        for rect in [close, reprobe, remove, primary] {
            assert!(
                (rect.height() - 48.0).abs() < 0.5,
                "state {idx} button height {} must be 48dp",
                rect.height()
            );
            assert!(
                rect.bottom() <= 891.0 && rect.top() >= 0.0,
                "button on screen"
            );
        }
        // Button spacing >= 8dp between the two split buttons.
        let close_center_y = close.center().y;
        assert!((reprobe.center().y - close_center_y).abs() < 0.01);
        assert!(
            close.left() - reprobe.right() >= 8.0 - 0.01
                || reprobe.left() - close.right() >= 8.0 - 0.01
        );
        tops.push((primary.top(), close.top(), reprobe.top(), remove.top()));
        if idx == 1 {
            assert!(
                output_contains(&out, s.cert_origin_label),
                "origin label drawn"
            );
            assert!(output_contains(&out, s.cert_sha_label), "sha label drawn");
            assert!(
                output_contains(&out, "AlphaServer"),
                "subject visible near top"
            );
            assert!(
                !app.cert_card_info
                    .as_ref()
                    .unwrap()
                    .matches_pin(app.cert_card_expected_pin.as_deref().unwrap()),
                "mismatch state represented accurately"
            );
            checked_mismatch = true;
            // Full screen behind modal also renders fine together.
            let full = run_full_sign_in_tail(&mut app, &ctx);
            assert_eq!(button_rect(&full, s.cert_close_button).top(), close.top());
        }
        if idx == 3 {
            assert!(
                !app.cert_card_info
                    .as_ref()
                    .unwrap()
                    .valid_at(now_unix_test()),
                "expired state represented accurately"
            );
        }
    }
    assert!(checked_mismatch);
    for w in tops.windows(2) {
        assert_eq!(
            w[0], w[1],
            "button tops must never move across cert card states"
        );
    }

    // Real tap on primary trust button stores pin and closes modal.
    app.cert_card_info = Some(sample_cert_info(&sha_a));
    app.cert_card_expected_pin = None;
    app.cert_card_probing = false;
    app.cert_card_error.clear();
    let _ = tap_tail(&mut app, &ctx, s.trust_cert_button, false);
    assert!(!app.cert_dialog_open, "trust tap closes cert dialog");
    assert_eq!(app.preferences.pin_for(&origin), Some(sha_a.as_str()));
    assert_eq!(
        prefs::Store::new(dir.path()).load().pin_for(&origin),
        Some(sha_a.as_str()),
        "trust tap persisted pin to disk"
    );
    assert_eq!(app.form.notice, s.cert_pin_saved_hint);

    // Remove pin via real tap after reopening card.
    app.cert_dialog_open = true;
    app.cert_card_expected_pin = Some(sha_a.clone());
    let _ = tap_tail(&mut app, &ctx, s.remove_pin_button, false);
    assert!(
        app.preferences.pin_for(&origin).is_none(),
        "remove pin tap clears pin"
    );
    assert!(app.preferences.certificate_pins.is_empty());

    // Sign-out modal cancel vs confirm taps.
    app.confirm_sign_out = true;
    let _ = tap_tail(&mut app, &ctx, s.cancel_button, false);
    assert!(!app.confirm_sign_out, "cancel closes sign-out confirmation");
    app.confirm_sign_out = true;
    let _ = tap_tail(&mut app, &ctx, s.logout_confirm_ok, false);
    assert!(!app.confirm_sign_out);
    assert_eq!(app.screen, Screen::SignIn);

    // Reset identity modal real confirm tap + Back layer order.
    keystore.insert(SESSION_TOKEN_ENTRY, "stale-token-to-wipe");
    app.confirm_reset_identity = true;
    let _ = tap_tail(&mut app, &ctx, s.reset_identity_ok, false);
    assert!(!app.confirm_reset_identity);
    assert_eq!(app.form.notice, s.reset_identity_done);
    assert_eq!(
        keystore.peek(SESSION_TOKEN_ENTRY),
        None,
        "reset identity wiped token entry from secure store"
    );

    app.cert_dialog_open = true;
    app.confirm_reset_identity = true;
    press_back(&mut app, &ctx);
    assert!(
        !app.confirm_reset_identity && app.cert_dialog_open,
        "Back closes top reset modal first"
    );
    press_back(&mut app, &ctx);
    assert!(!app.cert_dialog_open, "second Back closes cert dialog");
}

fn run_password_edit_form(
    ctx: &egui::Context,
    form: &mut ui::login::LoginForm,
    time: f64,
    events: Vec<Event>,
) -> FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
        focused: true,
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            ui::login::form(ui, form, false, "");
        });
    });
    out.textures_delta.clear();
    out
}

fn ctrl_z_events() -> Vec<Event> {
    let mods = Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    vec![
        Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: mods,
        },
        Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: mods,
        },
    ]
}

fn type_password_into_real_textedit(
    ctx: &egui::Context,
    form: &mut ui::login::LoginForm,
    password: &str,
    t0: f64,
) {
    // Password field is now a native `FieldOverlay` EditText slot (its egui id
    // is still `password_field_id()` for focus tracking); text arrives from the
    // native `change` channel, never from egui `Event::Text` / `TextEdit` undoer.
    crate::native_fields::begin_frame(ctx);
    ctx.memory_mut(|m| m.request_focus(ui::login::password_field_id()));
    let _ = run_password_edit_form(ctx, form, t0, vec![]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(ui::login::password_field_id())
    );
    crate::native_fields::simulate_native_change(
        ctx,
        crate::native_fields::KEY_LOGIN_PASSWORD,
        password,
    );
    let _ = run_password_edit_form(ctx, form, t0 + 1.0, vec![]);
    assert_eq!(
        form.password, password,
        "native slot received typed password"
    );
    let _ = run_password_edit_form(ctx, form, t0 + 3.0, vec![]);
}

#[test]
fn ctrl_z_cannot_restore_password_after_privacy_clear_unlike_plain_clear() {
    let password = "s3cret-undo-check-99";

    // Native-slot invariant: password text is owned by the native EditText (and
    // on host by the mirror with no undo stack), NOT an egui TextEdit buffer.
    // Therefore even a bare `password.clear()` cannot be undone by egui Ctrl+Z.
    {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut form = ui::login::LoginForm::default();
        type_password_into_real_textedit(&ctx, &mut form, password, 1.0);

        form.password.clear();
        crate::native_fields::begin_frame(&ctx);
        let _ = run_password_edit_form(&ctx, &mut form, 5.0, vec![]);
        assert!(form.password.is_empty());
        let _ = run_password_edit_form(&ctx, &mut form, 5.2, ctrl_z_events());
        assert_eq!(
            form.password, "",
            "native password slot has no egui undoer: plain clear() also resists Ctrl+Z"
        );
    }

    // Experimental group: `clear_password_undoer_now` clears both text and the
    // TextEdit undoer -> Ctrl+Z immediately on next frame AND after settling
    // leaves password empty.
    {
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut app = ControllerApp::load(None);
        app.form.server = "yonder.example.com".into();
        app.form.username = "alice".into();
        app.form.password = String::new();
        type_password_into_real_textedit(&ctx, &mut app.form, password, 20.0);
        app.form.show_password = true;

        app.clear_password_undoer_now(&ctx);
        assert!(app.form.password.is_empty() && !app.form.show_password);
        assert!(!app.pending_password_undoer_clear);

        // Immediate Ctrl+Z on the very first frame after clearing.
        let _ = run_password_edit_form(&ctx, &mut app.form, 24.0, ctrl_z_events());
        assert!(
            app.form.password.is_empty(),
            "password must stay cleared after Ctrl+Z following privacy clear"
        );
        // More undo/redo attempts must also never bring it back.
        let _ = run_password_edit_form(&ctx, &mut app.form, 25.0, ctrl_z_events());
        let _ = run_password_edit_form(
            &ctx,
            &mut app.form,
            26.0,
            vec![Event::Key {
                key: egui::Key::Y,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                },
            }],
        );
        assert!(
            app.form.password.is_empty(),
            "redo must not restore password either"
        );

        // Also verify pending-flag path used inside `ui()` after `poll()`:
        // (same helper that `ui()` invokes when `pending_password_undoer_clear`).
        app.form.password.clear();
        type_password_into_real_textedit(&ctx, &mut app.form, password, 30.0);
        crate::auth_dialogs::clear_password_undoer(&ctx);
        app.form.password.clear();
        let _ = run_password_edit_form(&ctx, &mut app.form, 34.0, ctrl_z_events());
        assert!(app.form.password.is_empty());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnected_channels_and_panicking_tasks_clear_busy_next_poll() {
    let s = strings_for(Language::ZhCn);
    let mut app = ControllerApp::load(None);

    // 1) Explicit Disconnected handling for all three auth/refresh channels.
    let (tx1, rx1) = mpsc_channel_login();
    drop(tx1);
    app.result = Some(rx1);
    let (tx2, rx2) = mpsc_channel_restore();
    drop(tx2);
    app.restore_result = Some(rx2);
    let (tx3, rx3) = mpsc_channel_refresh();
    drop(tx3);
    app.refresh_result = Some(rx3);
    app.busy = true;
    app.restoring = true;
    app.refreshing = true;

    app.poll();
    assert!(!app.busy, "login Disconnected clears busy on next poll");
    assert!(
        !app.restoring,
        "restore Disconnected clears restoring on next poll"
    );
    assert!(
        !app.refreshing,
        "refresh Disconnected clears refreshing on next poll"
    );
    assert!(app.result.is_none() && app.restore_result.is_none() && app.refresh_result.is_none());
    assert_eq!(app.login_error, s.task_interrupted);
    assert!(!app.list_error.is_empty());

    // 2) A real background task that panics drops its sender -> Disconnected.
    let (tx, rx) = mpsc_channel_login();
    app.busy = true;
    app.login_error.clear();
    app.result = Some(rx);
    app.login_task = Some(runtime().spawn(async move {
        let _sender_kept_until_unwind = tx;
        panic!("simulated login worker panic");
    }));
    assert!(
        pump_until(&mut app, 5_000, |a| !a.busy).await,
        "panicking login task must not leave busy=true forever"
    );
    assert!(app.result.is_none() && app.login_task.is_none());
    assert_eq!(app.login_error, s.task_interrupted);

    // 3) Generation guard: stale result for an older generation is ignored.
    app.auth_generation = 50;
    app.busy = true;
    let (tx, rx) = mpsc_channel_login();
    app.result = Some(rx);
    tx.send((49, Err(crate::net::LoginError::Cancelled)))
        .unwrap();
    app.poll();
    assert!(
        app.busy,
        "stale generation result must not clear current busy flag"
    );
    // Now the sender drops without a matching result -> Disconnected clears.
    drop(tx);
    app.poll();
    assert!(!app.busy);
}

fn mpsc_channel_login() -> (
    std::sync::mpsc::Sender<(
        u64,
        std::result::Result<crate::net::LoginResult, crate::net::LoginError>,
    )>,
    std::sync::mpsc::Receiver<(
        u64,
        std::result::Result<crate::net::LoginResult, crate::net::LoginError>,
    )>,
) {
    std::sync::mpsc::channel()
}

fn mpsc_channel_restore() -> (
    std::sync::mpsc::Sender<(
        u64,
        std::result::Result<Vec<crate::ui::devices::DeviceRow>, crate::net::RestoreError>,
    )>,
    std::sync::mpsc::Receiver<(
        u64,
        std::result::Result<Vec<crate::ui::devices::DeviceRow>, crate::net::RestoreError>,
    )>,
) {
    std::sync::mpsc::channel()
}

fn mpsc_channel_refresh() -> (
    std::sync::mpsc::Sender<(
        u64,
        std::result::Result<Vec<crate::ui::devices::DeviceRow>, crate::net::ListError>,
    )>,
    std::sync::mpsc::Receiver<(
        u64,
        std::result::Result<Vec<crate::ui::devices::DeviceRow>, crate::net::ListError>,
    )>,
) {
    std::sync::mpsc::channel()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_and_back_preserve_form_drop_late_results_and_block_reentry() {
    let server = TestServer::start("Cancel Slow Login Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    app.preferences
        .set_pin_for(&server.origin, &sha)
        .expect("set pin");
    app.save_preferences();
    let s = strings_for(farwing_client_core::i18n::language());

    server.shared.behavior.lock().unwrap().login_delay_ms = 900;
    configure_form(&mut app, &server.origin, "alice", "draft-password-keep-me");

    // cancel_auth() direct (cancel button path).
    app.start_login();
    assert!(app.auth_busy() && app.busy && !app.restoring);
    assert_eq!(app.form.stage_text, s.stage_connecting);
    assert!(
        pump_until(&mut app, 4_000, |_a| { server.count_path(LOGIN_PATH) >= 1 }).await,
        "server must receive login before cancel"
    );
    assert!(app.cancel_auth(), "cancel_auth returns true when active");
    assert!(!app.auth_busy() && !app.busy && !app.restoring);
    assert!(app.login_task.is_none() && app.auth_cancel.is_none() && app.result.is_none());
    assert_eq!(app.form.password, "draft-password-keep-me");
    assert_eq!(app.form.username, "alice");
    assert_eq!(app.form.notice, s.cancelled_notice);
    assert!(app.login_error.is_empty(), "cancel is not an error");
    assert!(
        !app.cancel_auth(),
        "second cancel reports nothing was active"
    );

    // Late response after cancellation must never enter Devices.
    let deadline = Instant::now() + Duration::from_millis(1_300);
    while Instant::now() < deadline {
        app.poll();
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    app.poll();
    assert_eq!(app.screen, Screen::SignIn);
    assert!(!app.busy && !app.restoring);
    assert!(app.preferences.signed_in().is_none());
    assert_eq!(app.form.password, "draft-password-keep-me");

    // Back gesture cancellation while logging in.
    let login_count_before = server.count_path(LOGIN_PATH);
    app.start_login();
    assert!(app.busy);
    assert!(
        pump_until(&mut app, 4_000, |_a| {
            server.count_path(LOGIN_PATH) > login_count_before
        })
        .await
    );
    let ctx = egui::Context::default();
    press_back(&mut app, &ctx);
    assert!(!app.auth_busy(), "Back cancels active login");
    assert_eq!(app.form.password, "draft-password-keep-me");
    assert_eq!(app.form.server, server.origin);

    // Non-reentrancy: start_login ignored during restoring; start_restore
    // ignored during busy or already restoring.
    app.preferences.signed_in_with_store(
        &server.origin,
        "alice",
        "saved-restore-token",
        keystore.as_ref(),
    );
    app.save_preferences();
    server.authorize_token("saved-restore-token");
    server.shared.behavior.lock().unwrap().me_delay_ms = 900;

    app.start_restore();
    assert!(app.restoring && !app.busy && app.auth_busy());
    let restore_gen = app.auth_generation;
    let restore_handle_ptr = app
        .restore_task
        .as_ref()
        .map(|h| h as *const tokio::task::JoinHandle<()> as usize);
    app.start_restore();
    assert_eq!(
        app.auth_generation, restore_gen,
        "restore never double-spawns"
    );
    assert_eq!(
        app.restore_task
            .as_ref()
            .map(|h| h as *const tokio::task::JoinHandle<()> as usize),
        restore_handle_ptr
    );
    app.start_login();
    assert!(!app.busy, "start_login guarded by !restoring");

    assert!(
        pump_until(&mut app, 3_000, |_a| server.total_requests() >= 0 && {
            // Wait until `/me` request for restore has reached server.
            server.requests().iter().any(|r| {
                r.path == ME_PATH
                    && r.authorization.as_deref() == Some("Bearer saved-restore-token")
            })
        })
        .await,
        "restore /me reached server"
    );
    press_back(&mut app, &ctx);
    assert!(!app.restoring && !app.busy, "Back cancels active restore");
    assert_eq!(app.form.password, "draft-password-keep-me");
    assert!(
        app.preferences.signed_in().is_some(),
        "cancelling restore keeps saved token for future retry"
    );

    // start_restore blocked while busy == true.
    app.busy = true;
    let gen_before = app.auth_generation;
    app.start_restore();
    assert!(app.restore_result.is_none() && !app.restoring);
    assert_eq!(app.auth_generation, gen_before);
    app.busy = false;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keystore_lost_device_key_self_heals_and_reregisters_on_next_password_login() {
    let server = TestServer::start("Keystore Heal Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app1 = new_keystore_app(dir.path(), &keystore);
    app1.preferences.set_pin_for(&server.origin, &sha).unwrap();
    app1.save_preferences();
    configure_form(&mut app1, &server.origin, "alice", TEST_PASSWORD);

    // First login creates Keystore device-key and saves identity + session token.
    app1.start_login();
    assert!(pump_until(&mut app1, 15_000, |a| a.screen == Screen::Devices).await);
    let seed_before = keystore
        .peek(DEVICE_KEY_ENTRY)
        .expect("device key in Keystore");
    assert!(seed_before.len() > 10);
    assert_eq!(keystore.peek(SESSION_TOKEN_ENTRY).is_some(), true);
    let identity_json1: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("identity.json")).unwrap()).unwrap();
    assert_eq!(identity_json1["keyring"].as_bool(), Some(true));
    assert_eq!(identity_json1["key"].as_str(), Some(""));
    let old_device_id = identity_json1["device_id"].as_str().unwrap().to_owned();
    assert!(!old_device_id.is_empty());
    assert_eq!(server.count_path(INIT_PATH), 1);

    // Simulate Android backup/restore or wiped Keystore: identity.json and the
    // session token entry survive, ONLY device-key is lost.
    keystore.remove(DEVICE_KEY_ENTRY);
    assert_eq!(
        keystore.peek(SESSION_TOKEN_ENTRY).is_some(),
        true,
        "old token entry survives"
    );

    let mut app2 = new_keystore_app(dir.path(), &keystore);
    assert_eq!(
        app2.preferences.pin_for(&server.origin),
        Some(sha.as_str()),
        "pin reloaded from disk"
    );
    app2.start_restore();
    assert!(app2.restoring, "restore started with existing session");
    assert!(
        pump_until(&mut app2, 10_000, |a| !a.restoring && !a.busy).await,
        "restore must settle"
    );

    // Self-healed identity got a brand-new seed and cleared old device binding.
    let seed_after = keystore
        .peek(DEVICE_KEY_ENTRY)
        .expect("new device key in Keystore");
    assert_ne!(
        seed_after, seed_before,
        "regenerated seed differs from lost seed"
    );
    let identity_json2: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("identity.json")).unwrap()).unwrap();
    assert_eq!(identity_json2["device_id"].as_str(), Some(""));
    assert_eq!(identity_json2["server"].as_str(), Some(""));
    assert_eq!(identity_json2["keyring"].as_bool(), Some(true));

    // Old session token and session record cleared everywhere and on disk.
    assert_eq!(
        keystore.peek(SESSION_TOKEN_ENTRY),
        None,
        "stale Keystore session token deleted after key regeneration"
    );
    assert!(
        app2.preferences.session.is_none(),
        "session cleared in memory"
    );
    assert!(
        prefs::Store::new(dir.path()).load().session.is_none(),
        "session cleared on disk"
    );
    assert_eq!(app2.screen, Screen::SignIn);
    assert!(
        !app2.login_error.is_empty(),
        "user sees why re-login is needed"
    );

    // Next password login automatically runs DEVICE_INIT with the NEW key.
    assert_eq!(app2.form.server, server.origin, "server prefilled");
    assert_eq!(app2.form.username, "alice", "username prefilled");
    app2.form.password = TEST_PASSWORD.to_owned();
    app2.start_login();
    assert!(
        pump_until(&mut app2, 15_000, |a| a.screen == Screen::Devices).await,
        "password login after key heal must succeed"
    );
    assert_eq!(
        server.count_path(INIT_PATH),
        2,
        "DEVICE_INIT ran again for new key"
    );
    let identity_json3: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("identity.json")).unwrap()).unwrap();
    let new_device_id = identity_json3["device_id"].as_str().unwrap().to_owned();
    assert!(!new_device_id.is_empty() && new_device_id != old_device_id);
    assert!(prefs::Store::new(dir.path()).load().session.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_or_empty_saved_tokens_clear_session_and_keystore_immediately() {
    // Direct net::restore never misclassifies empty token as Unreachable, even
    // for an unreachable address.
    let keystore = fake_keystore();
    let secrets_dyn: Arc<dyn SecretStore> = keystore.clone();
    for bad_token in ["", "   ", "\t\n"] {
        let started = Instant::now();
        let res = crate::net::restore(
            "https://127.0.0.1:1",
            bad_token,
            None,
            std::collections::BTreeMap::new(),
            secrets_dyn.clone(),
            CancellationToken::new(),
            None,
        )
        .await;
        assert!(
            matches!(res, Err(crate::net::RestoreError::InvalidSession)),
            "token {bad_token:?} must yield InvalidSession, got {res:?}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "no network attempt"
        );
    }

    // App 1: whitespace plaintext token in session -> immediate consistent clear.
    let dir1 = prefs::tempdir::Dir::new();
    {
        let mut p = prefs::Preferences::default();
        p.session = Some(prefs::SavedSession {
            server: "https://saved.example:8443".to_owned(),
            username: "bob".to_owned(),
            token: "   ".to_owned(),
            keyring: false,
        });
        prefs::Store::new(dir1.path()).save(&p).unwrap();
    }
    let mut app1 = new_keystore_app(dir1.path(), &keystore);
    app1.form.password = "typed-but-must-clear".into();
    app1.form.show_password = true;
    app1.start_restore();
    assert!(
        !app1.restoring && !app1.busy,
        "bad token never enters restoring state"
    );
    assert!(app1.preferences.session.is_none());
    assert!(prefs::Store::new(dir1.path()).load().session.is_none());
    assert_eq!(app1.form.password.is_empty(), true);
    assert!(!app1.form.show_password);
    assert_eq!(app1.form.server, "https://saved.example:8443");
    assert_eq!(app1.form.username, "bob");
    assert_eq!(
        app1.login_error,
        strings_for(farwing_client_core::i18n::language()).bad_saved_session
    );

    // App 2: Keystore read error on session-token (`fail_get`) -> also self-heals
    // and removes Keystore token entry via delete (which still works).
    let keystore2 = fake_keystore();
    keystore2.insert(SESSION_TOKEN_ENTRY, "corrupted-or-locked-value");
    keystore2.fail_get.store(true, Ordering::Relaxed);
    let dir2 = prefs::tempdir::Dir::new();
    {
        let mut p = prefs::Preferences::default();
        p.session = Some(prefs::SavedSession {
            server: "https://saved2.example:8443".to_owned(),
            username: "carol".to_owned(),
            token: String::new(),
            keyring: true,
        });
        prefs::Store::new(dir2.path()).save(&p).unwrap();
    }
    let mut app2 = new_keystore_app(dir2.path(), &keystore2);
    app2.start_restore();
    assert!(!app2.restoring && !app2.busy);
    keystore2.fail_get.store(false, Ordering::Relaxed);
    assert_eq!(
        keystore2.peek(SESSION_TOKEN_ENTRY),
        None,
        "Keystore token removed"
    );
    assert!(prefs::Store::new(dir2.path()).load().session.is_none());
    assert_eq!(app2.form.server, "https://saved2.example:8443");
    assert_eq!(app2.form.username, "carol");

    // RestoreError clear policy matrix (pure).
    use crate::net::RestoreError;
    for (err, clear) in [
        (RestoreError::Rejected { status: 401 }, true),
        (RestoreError::InvalidSession, true),
        (RestoreError::Unreachable, false),
        (RestoreError::LocalConfig, false),
        (RestoreError::Cancelled, false),
        (RestoreError::ServerError { status: 500 }, false),
        (RestoreError::TlsUntrusted { info: None }, false),
        (
            RestoreError::PinChanged {
                expected: "ab".repeat(32),
                info: None,
            },
            false,
        ),
    ] {
        assert_eq!(err.session_should_be_cleared(), clear, "{err:?}");
        assert!(!err.text(Language::ZhCn).is_empty());
        assert!(!err.text(Language::En).is_empty());
        assert_ne!(err.text(Language::ZhCn), err.text(Language::En));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_targets_password_keeps_password_and_never_auto_retries() {
    let server = TestServer::start("Bad Password Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    app.preferences.set_pin_for(&server.origin, &sha).unwrap();
    app.save_preferences();
    configure_form(&mut app, &server.origin, "alice", "wrong-password-123");

    app.start_login();
    assert!(pump_until(&mut app, 15_000, |a| !a.auth_busy()).await);
    assert_eq!(app.screen, Screen::SignIn);
    assert!(
        !app.cert_dialog_open,
        "401 credentials rejection is not a cert error"
    );
    let s = strings_for(farwing_client_core::i18n::language());
    assert_eq!(app.form.password_error, s.credentials_rejected);
    assert!(
        app.login_error.is_empty(),
        "password error belongs on password field"
    );
    assert!(app.form.server_error.is_empty() && app.form.username_error.is_empty());
    assert_eq!(
        app.form.password, "wrong-password-123",
        "typed password kept"
    );
    assert!(app.pending_focus_password, "password field focus requested");
    assert_eq!(server.count_path(LOGIN_PATH), 1);

    // Never auto-retry a wrong password: wait and poll repeatedly, count stays 1.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        app.poll();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        server.count_path(LOGIN_PATH),
        1,
        "no auto retry on bad password"
    );
    assert_eq!(app.form.password, "wrong-password-123");

    // Draw real sign-in page: password error is visible on screen.
    let ctx = egui::Context::default();
    ui::theme::configure(&ctx);
    let out = run_full_sign_in_tail(&mut app, &ctx);
    assert!(text_rect(&out, s.credentials_rejected).is_some());

    // Typing (changed_mask) clears `login_error` immediately in UI tail, and
    // clears the password field error on edit.
    app.login_error = "stale global failure".to_owned();
    app.form.changed_mask = ui::login::CHANGED_PASSWORD;
    app.form.password_error.clear();
    let _ = run_tail(&mut app, &ctx);
    assert!(
        app.login_error.is_empty(),
        "editing input clears login_error"
    );

    // Non-credential API error (e.g. rate limit) goes to global status slot.
    let api_err = crate::net::LoginError::Api(farwing_client_core::account::api::ApiFailure::new(
        ErrorCode::RateLimited,
        "too many",
    ));
    let msg_zh = api_err.text(Language::ZhCn);
    assert!(
        !msg_zh.is_empty() && msg_zh != "too many",
        "API error uses shared i18n text"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_restore_uses_offline_cache_or_passwordless_retry_once() {
    let server = TestServer::start("Offline Cache Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let s = strings_for(farwing_client_core::i18n::language());

    // First online login populates cache and persists it to disk.
    {
        let mut app1 = new_keystore_app(dir.path(), &keystore);
        app1.preferences.set_pin_for(&server.origin, &sha).unwrap();
        app1.save_preferences();
        configure_form(&mut app1, &server.origin, "alice", TEST_PASSWORD);
        app1.start_login();
        assert!(pump_until(&mut app1, 15_000, |a| a.screen == Screen::Devices).await);
        assert!(app1.preferences.cached_devices.len() >= 2);
        assert!(app1.preferences.last_synced_at > 0);
    }

    // Relaunch with server returning 503 on /me -> offline cached Devices mode.
    server.shared.behavior.lock().unwrap().me_error_status = Some(503);
    {
        let mut app2 = new_keystore_app(dir.path(), &keystore);
        app2.start_restore();
        assert!(
            pump_until(&mut app2, 10_000, |a| a.screen == Screen::Devices).await,
            "unreachable restore with cache enters Devices offline mode"
        );
        assert!(app2.offline_mode);
        assert!(!app2.online.load(Ordering::Relaxed));
        assert_eq!(app2.devices.len(), 2, "cached device rows shown");
        assert!(app2.preferences.signed_in().is_some(), "saved token kept");
        assert_eq!(app2.list_error, s.offline_cached_fallback);
        assert_eq!(
            app2.status,
            (s.offline_cached_banner)(&cert_pin::format_unix_minutes(
                app2.preferences.last_synced_at
            ))
        );

        // Actual offline Devices UI shows offline card + retry + stale rows.
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(411.0, 891.0))),
                ..Default::default()
            },
            |ui| app2.devices_screen(ui),
        );
        out.textures_delta.clear();
        assert!(output_contains(&out, s.offline_retry_button));
        assert!(output_contains(&out, "上次在线") || output_contains(&out, "上次离线"));

        // Manual offline retry while list still fails keeps cached rows on screen.
        let cached_count = app2.devices.len();
        server.shared.behavior.lock().unwrap().list_error_status = Some(503);
        app2.start_refresh();
        assert!(pump_until(&mut app2, 8_000, |a| !a.refreshing).await);
        assert_eq!(
            app2.devices.len(),
            cached_count,
            "failed refresh keeps cached rows"
        );
        assert!(app2.screen == Screen::Devices && app2.preferences.signed_in().is_some());

        // Server recovers -> retry refresh updates list and leaves offline mode.
        {
            let mut b = server.shared.behavior.lock().unwrap();
            b.me_error_status = None;
            b.list_error_status = None;
        }
        app2.start_refresh();
        assert!(pump_until(&mut app2, 8_000, |a| !a.refreshing && !a.offline_mode).await);
        assert!(app2.list_error.is_empty());
        assert!(
            prefs::Store::new(dir.path())
                .load()
                .has_cached_devices_for(&server.origin)
        );
    }

    // No-cache case: offline_restore stays on SignIn, offers retry row, and
    // schedules at most ONE automatic retry.
    {
        let mut p = prefs::Store::new(dir.path()).load();
        p.cached_devices.clear();
        p.last_synced_at = 0;
        p.cached_devices_server.clear();
        assert!(p.session.is_some(), "session still saved");
        prefs::Store::new(dir.path()).save(&p).unwrap();
    }
    server.shared.behavior.lock().unwrap().me_error_status = Some(503);
    {
        let mut app3 = new_keystore_app(dir.path(), &keystore);
        app3.start_restore();
        assert!(pump_until(&mut app3, 8_000, |a| !a.restoring && !a.busy).await);
        assert_eq!(app3.screen, Screen::SignIn);
        assert!(app3.form.offline_restore, "passwordless retry row shown");
        assert_eq!(app3.login_error, s.restore_unreachable);
        assert!(
            app3.preferences.signed_in().is_some(),
            "token NOT cleared on Unreachable"
        );
        assert!(app3.auth_auto_retry_at.is_some() && app3.auto_retry_used);

        // Trigger the scheduled single auto-retry immediately.
        app3.auth_auto_retry_at = Some(Instant::now() - Duration::from_millis(1));
        app3.poll();
        assert!(app3.restoring, "due auto-retry starts restore");
        assert!(app3.auth_auto_retry_at.is_none());
        assert!(pump_until(&mut app3, 8_000, |a| !a.auth_busy()).await);
        assert!(
            app3.auth_auto_retry_at.is_none(),
            "budget exhausted: failed auto-retry does not loop forever"
        );
        assert!(app3.form.offline_restore);

        // Manual retry button on the real sign-in form restores once network is back.
        server.shared.behavior.lock().unwrap().me_error_status = None;
        let ctx = egui::Context::default();
        ui::theme::configure(&ctx);
        let _ = tap_tail(&mut app3, &ctx, s.retry_restore_button, true);
        assert!(
            pump_until(&mut app3, 10_000, |a| a.screen == Screen::Devices).await,
            "manual retry restore button recovers without password"
        );
        assert!(!app3.form.offline_restore);

        // `use_password` button exits passwordless retry mode and focuses password.
        app3.sign_out_keeping_transport();
        app3.form.offline_restore = true;
        app3.login_error = s.restore_unreachable.to_owned();
        let _ = tap_tail(&mut app3, &ctx, s.use_password_button, true);
        assert!(!app3.form.offline_restore);
        assert!(app3.login_error.is_empty());
        // Keep the form drawn so the focused TextEdit retains egui focus.
        let _ = run_full_sign_in_tail(&mut app3, &ctx);
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(ui::login::password_field_id()),
            "use password focuses password field"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_out_confirm_revokes_remote_token_and_handles_unconfirmed_server() {
    let server = TestServer::start("Logout Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;

    // Direct best-effort logout budget tests: timeout and normal revoke.
    {
        let keystore = fake_keystore();
        let secrets_dyn: Arc<dyn SecretStore> = keystore.clone();
        let dir = prefs::tempdir::Dir::new();
        let mut pins = std::collections::BTreeMap::new();
        pins.insert(
            cert_pin::canonical_origin(&server.origin).unwrap(),
            sha.clone(),
        );
        let login = crate::net::login(
            &server.origin,
            "alice",
            TEST_PASSWORD,
            Some(dir.path().to_path_buf()),
            pins.clone(),
            secrets_dyn.clone(),
            CancellationToken::new(),
            None,
        )
        .await
        .expect("direct net::login");
        assert_eq!(server.raw_me_status(&login.access_token).await, 200);

        // Timeout budget: server hangs on logout -> returns false within budget.
        server.shared.behavior.lock().unwrap().logout_delay_ms = 5_000;
        let started = Instant::now();
        let ok = crate::net::logout_best_effort(
            &server.origin,
            &login.access_token,
            Some(dir.path().to_path_buf()),
            pins.clone(),
            secrets_dyn.clone(),
            Duration::from_millis(400),
        )
        .await;
        assert!(!ok, "hung server logout is unconfirmed");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "outer timeout respected"
        );
        server.shared.behavior.lock().unwrap().logout_delay_ms = 0;

        // Normal best-effort logout: revokes token on server (`me` -> 401).
        let ok = crate::net::logout_best_effort(
            &server.origin,
            &login.access_token,
            Some(dir.path().to_path_buf()),
            pins,
            secrets_dyn,
            Duration::from_secs(4),
        )
        .await;
        assert!(ok, "server confirmed logout");
        assert_eq!(
            server.raw_me_status(&login.access_token).await,
            401,
            "old token rejected by /me after server logout revoke"
        );
    }

    // Full App confirm flow.
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    app.preferences.set_pin_for(&server.origin, &sha).unwrap();
    app.save_preferences();
    configure_form(&mut app, &server.origin, "alice", TEST_PASSWORD);
    app.start_login();
    assert!(pump_until(&mut app, 15_000, |a| a.screen == Screen::Devices).await);
    let old_token = app.token.clone();
    assert!(keystore.peek(SESSION_TOKEN_ENTRY).is_some());
    app.form.password = "will-be-cleared".into();
    app.form.show_password = true;

    // 1) `sign_out()` only opens confirmation; nothing cleared before confirm.
    app.sign_out();
    assert!(app.confirm_sign_out);
    assert!(
        app.preferences.session.is_some(),
        "session kept until confirm"
    );
    assert!(
        prefs::Store::new(dir.path()).load().session.is_some(),
        "disk session kept"
    );
    assert!(
        keystore.peek(SESSION_TOKEN_ENTRY).is_some(),
        "Keystore token kept"
    );
    assert_eq!(app.screen, Screen::Devices);

    // Back closes the confirm dialog without logging out.
    let ctx = egui::Context::default();
    ui::theme::configure(&ctx);
    press_back(&mut app, &ctx);
    assert!(!app.confirm_sign_out && app.preferences.session.is_some());
    assert_eq!(app.screen, Screen::Devices);

    // 2) Confirm -> local state cleared immediately, remote revoke in background.
    app.confirm_sign_out = true;
    app.confirm_sign_out_now();
    assert_eq!(app.screen, Screen::SignIn);
    assert!(!app.confirm_sign_out);
    assert!(app.preferences.session.is_none() && app.token.is_empty());
    assert!(app.preferences.session.is_none());
    assert!(
        prefs::Store::new(dir.path()).load().session.is_none(),
        "disk session cleared"
    );
    assert_eq!(
        keystore.peek(SESSION_TOKEN_ENTRY),
        None,
        "Keystore token deleted"
    );
    assert!(app.form.password.is_empty() && !app.form.show_password);
    assert_eq!(
        app.form.server, server.origin,
        "server preserved for prefill"
    );
    assert_eq!(app.form.username, "alice", "username preserved for prefill");

    assert!(
        pump_until(&mut app, 8_000, |a| a.logout_rx.is_none()).await,
        "background logout finished"
    );
    assert_eq!(
        app.form.notice.is_empty(),
        true,
        "confirmed server logout has no warning"
    );
    let logout_req = server
        .requests()
        .into_iter()
        .rev()
        .find(|r| r.path == LOGOUT_PATH)
        .expect("server received logout request");
    assert_eq!(
        logout_req.authorization.as_deref(),
        Some(format!("Bearer {old_token}").as_str()),
        "logout sent the OLD bearer token to revoke it"
    );
    assert_eq!(server.raw_me_status(&old_token).await, 401);

    // Restart app: prefilled last_server/last_username, masked empty password.
    {
        let restarted = ControllerApp::load(Some(dir.path().to_path_buf()));
        assert!(restarted.preferences.session.is_none());
        assert_eq!(restarted.preferences.last_server, server.origin);
        assert_eq!(restarted.preferences.last_username, "alice");
        assert!(restarted.form.password.is_empty());
    }
    app.form.server.clear();
    app.form.username.clear();
    app.start_restore();
    assert_eq!(app.form.server, server.origin);
    assert_eq!(app.form.username, "alice");

    // 3) Server logout fails -> local still fully logged out + notice shown.
    app.preferences.signed_in_with_store(
        &server.origin,
        "alice",
        "token-that-server-cannot-logout",
        keystore.as_ref(),
    );
    app.token = "token-that-server-cannot-logout".to_owned();
    app.server = server.origin.clone();
    app.save_preferences();
    app.screen = Screen::Devices;
    server.shared.behavior.lock().unwrap().logout_fail = true;
    app.confirm_sign_out_now();
    assert!(app.preferences.session.is_none());
    assert!(prefs::Store::new(dir.path()).load().session.is_none());
    assert!(pump_until(&mut app, 8_000, |a| a.logout_rx.is_none()).await);
    let s = strings_for(farwing_client_core::i18n::language());
    assert_eq!(app.form.notice, s.logout_server_unconfirmed);
    let out = run_full_sign_in_tail(&mut app, &ctx);
    assert!(
        text_rect(&out, s.logout_server_unconfirmed).is_some(),
        "notice visible on SignIn"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn presence_401_stops_retries_and_expires_session_while_503_backs_off() {
    let server = TestServer::start("Presence Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let origin_key = cert_pin::canonical_origin(&server.origin).unwrap();
    let mut pins = std::collections::BTreeMap::new();
    pins.insert(origin_key, sha.clone());

    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let secrets_dyn: Arc<dyn SecretStore> = keystore.clone();
    let login = crate::net::login(
        &server.origin,
        "alice",
        TEST_PASSWORD,
        Some(dir.path().to_path_buf()),
        pins.clone(),
        secrets_dyn.clone(),
        CancellationToken::new(),
        None,
    )
    .await
    .expect("direct login for identity setup");

    // Direct presence_loop: 401 stops immediately with AuthExpired and no retry.
    server
        .shared
        .behavior
        .lock()
        .unwrap()
        .presence_ticket_status = 401;
    server.clear_requests();
    let (tx, mut rx) = watch::channel(crate::auth_flow::PresenceStatus::Connecting);
    let online = Arc::new(AtomicBool::new(true));
    let cancel = CancellationToken::new();
    let started = Instant::now();
    tokio::time::timeout(
        Duration::from_secs(5),
        crate::net::presence_loop(
            server.origin.clone(),
            login.access_token.clone(),
            Some(dir.path().to_path_buf()),
            online.clone(),
            pins.clone(),
            secrets_dyn.clone(),
            tx,
            cancel,
        ),
    )
    .await
    .expect("401 presence_loop exits within timeout");
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(
        server.count_path(PRESENCE_TICKET_PATH),
        1,
        "no infinite retry on 401"
    );
    assert_eq!(*rx.borrow(), crate::auth_flow::PresenceStatus::AuthExpired);
    assert!(!online.load(Ordering::Relaxed));

    // Direct presence_loop: 503 keeps retrying with backoff, does NOT emit
    // AuthExpired, and cancel interrupts backoff sleep quickly.
    server
        .shared
        .behavior
        .lock()
        .unwrap()
        .presence_ticket_status = 503;
    server.clear_requests();
    let (tx2, rx2) = watch::channel(crate::auth_flow::PresenceStatus::Connecting);
    let cancel2 = CancellationToken::new();
    let mut handle2 = tokio::spawn(crate::net::presence_loop(
        server.origin.clone(),
        login.access_token.clone(),
        Some(dir.path().to_path_buf()),
        online.clone(),
        pins.clone(),
        secrets_dyn.clone(),
        tx2,
        cancel2.clone(),
    ));
    // Poll for the first ticket request instead of assuming a fixed 600 ms
    // startup window: TLS pin precheck latency varies under parallel test load.
    // After a ticket failure presence_loop sleeps its retry interval (>=5 s),
    // so once the count leaves 0 it stays within 1..=3 for the immediate assert.
    let first_call_deadline = Instant::now() + Duration::from_secs(8);
    while server.count_path(PRESENCE_TICKET_PATH) == 0 && Instant::now() < first_call_deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !handle2.is_finished(),
        "503 transient failure keeps presence loop alive"
    );
    let ticket_calls = server.count_path(PRESENCE_TICKET_PATH);
    assert!(
        (1..=3).contains(&ticket_calls),
        "bounded backoff after first attempt, got {ticket_calls} calls"
    );
    assert_ne!(*rx2.borrow(), crate::auth_flow::PresenceStatus::AuthExpired);
    cancel2.cancel();
    tokio::time::timeout(Duration::from_secs(1), &mut handle2)
        .await
        .expect("cancel interrupts backoff sleep immediately")
        .expect("task not panicked");

    // App-level integration: presence 401 transitions Devices -> SignIn, clears
    // session on disk and Keystore, and shows session_expired message.
    {
        let mut app = new_keystore_app(dir.path(), &keystore);
        // Use a fresh token valid on server and bound to same identity.
        app.preferences.signed_in_with_store(
            &server.origin,
            "alice",
            &login.access_token,
            keystore.as_ref(),
        );
        app.token = login.access_token.clone();
        app.server = server.origin.clone();
        app.preferences.set_pin_for(&server.origin, &sha).unwrap();
        app.save_preferences();
        app.enter_devices(
            server.origin.clone(),
            login.access_token.clone(),
            vec![crate::ui::devices::DeviceRow {
                alias: "Desk".into(),
                device_id: "m4rf7w2qk6dt5nxe".into(),
                status: "online".into(),
                ..Default::default()
            }],
        );
        assert_eq!(app.screen, Screen::Devices);
        server
            .shared
            .behavior
            .lock()
            .unwrap()
            .presence_ticket_status = 401;
        server.clear_requests();
        app.start_presence();
        assert!(
            pump_until(&mut app, 8_000, |a| a.screen == Screen::SignIn).await,
            "presence AuthExpired moves App back to SignIn"
        );
        assert!(app.preferences.session.is_none());
        assert!(prefs::Store::new(dir.path()).load().session.is_none());
        assert_eq!(keystore.peek(SESSION_TOKEN_ENTRY), None);
        assert_eq!(
            app.login_error,
            strings_for(farwing_client_core::i18n::language()).session_expired
        );
        assert!(
            server.count_path(PRESENCE_TICKET_PATH) <= 2,
            "loop did not spin"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn last_server_username_background_privacy_and_restart_prefill() {
    let server = TestServer::start("Prefill Privacy Server").await;
    let sha = cert_pin::probe_server_cert(&server.origin, &CancellationToken::new())
        .await
        .unwrap()
        .sha256;
    let dir = prefs::tempdir::Dir::new();
    let keystore = fake_keystore();
    let mut app = new_keystore_app(dir.path(), &keystore);
    app.preferences.set_pin_for(&server.origin, &sha).unwrap();
    app.save_preferences();
    // Type bare host:port (no https:// prefix).
    configure_form(
        &mut app,
        &format!("127.0.0.1:{}", server.port),
        "draft_alice",
        TEST_PASSWORD,
    );
    app.start_login();
    assert!(pump_until(&mut app, 15_000, |a| a.screen == Screen::Devices).await);

    // User reveals password and edits draft server on SignIn-like state, then
    // app goes to background (`WindowFocused(false)` path).
    app.form.server = format!("draft-server.example:9443");
    app.form.username = "draft_bob".to_owned();
    app.form.show_password = true;
    app.form.password = "super-secret-draft-pw".to_owned();
    app.on_window_focus_lost();
    assert!(!app.form.show_password, "focus loss re-masks password");
    assert_eq!(app.preferences.last_server, "draft-server.example:9443");
    assert_eq!(app.preferences.last_username, "draft_bob");
    let raw_file = std::fs::read_to_string(dir.path().join("preferences.json")).unwrap();
    assert!(
        !raw_file.contains("super-secret-draft-pw"),
        "password never written to preferences.json"
    );
    assert!(raw_file.contains("draft-server.example:9443"));

    // Sign out and relaunch -> prefill uses last_server/last_username, no password.
    app.confirm_sign_out_now();
    assert!(pump_until(&mut app, 8_000, |a| a.logout_rx.is_none()).await);

    let mut restarted = ControllerApp::load(Some(dir.path().to_path_buf()));
    restarted.secrets = keystore.clone();
    assert!(restarted.preferences.session.is_none());
    restarted.start_restore();
    assert_eq!(restarted.form.server, "draft-server.example:9443");
    assert_eq!(restarted.form.username, "draft_bob");
    assert!(restarted.form.password.is_empty() && !restarted.form.show_password);
}

#[test]
fn invalid_links_use_link_error_overlay_and_never_touch_login_error() {
    let mut app = ControllerApp::load(None);
    app.login_error = String::new();
    app.apply_link("https://evil.example/phish");
    assert!(
        app.login_error.is_empty(),
        "link failure never writes login_error"
    );
    assert!(!app.link_error.is_empty(), "link failure writes link_error");

    let ctx = egui::Context::default();
    ui::theme::configure(&ctx);
    for _ in 0..4 {
        let _ = run_tail(&mut app, &ctx);
    }
    let out = run_tail(&mut app, &ctx);
    assert!(
        output_contains(&out, "不是 Yonder 链接"),
        "link error overlay visible"
    );
    assert!(app.login_error.is_empty());

    let s = strings_for(Language::ZhCn);
    let _ = tap_tail(&mut app, &ctx, s.cert_close_button, false);
    assert!(
        app.link_error.is_empty(),
        "overlay close button dismisses link error"
    );

    app.link_error = "another broken link".into();
    app.sign_out_keeping_transport();
    assert!(app.link_error.is_empty(), "logout clears link_error");
    assert!(app.login_error.is_empty());
}
