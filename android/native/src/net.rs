//! Minimal Phase 1 account path for the Android controller.
//!
//! It speaks the same signed HTTPS control plane as the desktop client, but
//! keeps only what login and device listing need. The device key is stored in
//! the app's private files directory; Keystore wrapping comes with the Phase 1
//! secure-storage follow-up.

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

#[derive(Clone, Debug)]
pub struct DeviceRow {
    pub alias: String,
    pub platform: String,
    pub status: String,
    pub device_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedIdentity {
    client_id: String,
    key: String,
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
            return serde_json::from_slice(&bytes).context("parse Android identity");
        }

        let key = DeviceKey::generate();
        let identity = Self {
            client_id: uuid::Uuid::new_v4().to_string(),
            key: crypto::b64(&key.seed()),
            device_id: String::new(),
            server: String::new(),
        };
        if let Some(path) = &path {
            save_identity(path, &identity)?;
        }
        Ok(identity)
    }

    fn key(&self) -> Result<DeviceKey> {
        let seed: [u8; 32] = crypto::unb64(&self.key)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .context("saved Android device key is invalid")?;
        Ok(DeviceKey::from_seed(&seed))
    }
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

fn device_rows(list: api::DeviceList) -> Vec<DeviceRow> {
    let mut rows = Vec::new();
    for device in std::iter::once(list.current_device)
        .chain(list.own)
        .chain(list.shared)
    {
        rows.push(DeviceRow {
            alias: if device.alias.is_empty() {
                device.device_id.clone()
            } else {
                device.alias
            },
            platform: match device.platform {
                Platform::Windows => "Windows",
                Platform::Linux => "Linux",
                Platform::Macos => "macOS",
                Platform::Android => "Android",
                Platform::Ios => "iOS",
                Platform::Web => "Web",
                Platform::Unknown => "未知",
            }
            .to_owned(),
            status: if device.status == api::STATUS_ONLINE {
                "在线"
            } else {
                "离线"
            }
            .to_owned(),
            device_id: device.device_id,
        });
    }
    rows
}

/// Register this installation if needed, sign in, and fetch the device list.
pub async fn login(
    server: &str,
    username: &str,
    password: &str,
    data_dir: Option<PathBuf>,
) -> Result<Vec<DeviceRow>> {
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

    let list: api::DeviceList = send(
        &client,
        Method::GET,
        &url(&base, api::path::DEVICES),
        signed_headers(
            &identity,
            &key,
            "GET",
            api::path::DEVICES,
            &[],
            Some(&login.access_token),
        )?,
        None,
    )
    .await
    .context("list devices")?;

    Ok(device_rows(list))
}
