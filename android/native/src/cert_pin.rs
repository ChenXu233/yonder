//! Certificate inspection and SHA-256 pin helpers for the Android sign-in flow.
//!
//! Upstream `probe_certificate` only returns `sha256` and `trusted_by_system`
//! (checked against `rustls-native-certs`, which is usually empty on Android).
//! [`probe_server_cert`] performs the same TLS probe with public rustls/tokio
//! types and records the leaf DER so the UI can show subject, issuer, validity,
//! an accurate Mozilla-root trust decision (matching `net::server_config`), and
//! the SHA-256 fingerprint. Pins are keyed by canonical origin and stored as
//! 64-character lower-case hex (the exact format `ServerConfig` produces).

use farwing_client_core::account::server::ServerConfig;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Canonical `https://host[:port]` key shared with `ServerConfig::origin()`.
/// Rejects non-HTTPS schemes, empty hosts and userinfo.
pub(crate) fn canonical_origin(address: &str) -> anyhow::Result<String> {
    Ok(ServerConfig::new(address, None, None)?.origin().to_owned())
}

/// Lower-case 64-hex digest (ignores `:`/space/`-` separators), if well formed.
pub(crate) fn normalize_sha256(value: &str) -> Option<String> {
    let digits: String = value
        .chars()
        .filter(|c| !matches!(c, ':' | ' ' | '-'))
        .collect();
    if digits.len() == 64 && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(digits.to_ascii_lowercase())
    } else {
        None
    }
}

pub(crate) fn same_fingerprint(left: &str, right: &str) -> bool {
    match (normalize_sha256(left), normalize_sha256(right)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// Display format: lower-case hex bytes joined by `:` (`aa:bb:...`, 32 pairs).
/// Storage and `ServerConfig` keep the unseparated lower-case hex string.
pub(crate) fn format_fingerprint(sha256: &str) -> String {
    let digits = normalize_sha256(sha256).unwrap_or_else(|| sha256.to_owned());
    digits
        .as_bytes()
        .chunks(2)
        .map(|pair| std::str::from_utf8(pair).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(":")
}

/// UTC `YYYY-MM-DD` for Unix seconds (pure calendar math, no locale/timezone).
pub(crate) fn format_unix_date(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
}

/// UTC `YYYY-MM-DD HH:MM` for Unix milliseconds.
pub(crate) fn format_unix_minutes(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1_000);
    let rem = secs.rem_euclid(86_400);
    let hh = rem / 3_600;
    let mm = (rem % 3_600) / 60;
    format!("{} {hh:02}:{mm:02}", format_unix_date(secs))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServerCertInfo {
    pub origin: String,
    /// Leaf certificate SHA-256, 64 lower-case hex characters (no separators).
    pub sha256: String,
    pub subject: String,
    pub issuer: String,
    pub not_before_unix: i64,
    pub not_after_unix: i64,
    /// Whether the chain validates against the roots `net::server_config` trusts.
    pub trusted_by_system: bool,
}

impl ServerCertInfo {
    pub fn matches_pin(&self, pin: &str) -> bool {
        same_fingerprint(&self.sha256, pin)
    }

    pub fn valid_at(&self, now_unix: i64) -> bool {
        self.not_before_unix <= now_unix && now_unix <= self.not_after_unix
    }

    pub fn validity_text(&self) -> String {
        format!(
            "{} — {}",
            format_unix_date(self.not_before_unix),
            format_unix_date(self.not_after_unix)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CertProbeError {
    InvalidAddress,
    Timeout,
    Connect(std::io::ErrorKind),
    Handshake(String),
    CertificateParse,
    Cancelled,
}

impl std::fmt::Display for CertProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidAddress => f.write_str("invalid server address"),
            Self::Timeout => f.write_str("certificate probe timed out"),
            Self::Connect(kind) => write!(f, "TCP connect failed ({kind:?})"),
            Self::Handshake(reason) => write!(f, "TLS handshake failed: {reason}"),
            Self::CertificateParse => f.write_str("failed to parse server certificate"),
            Self::Cancelled => f.write_str("certificate probe cancelled"),
        }
    }
}

impl std::error::Error for CertProbeError {}

fn mozilla_webpki() -> Option<Arc<WebPkiServerVerifier>> {
    static VERIFIER: OnceLock<Option<Arc<WebPkiServerVerifier>>> = OnceLock::new();
    VERIFIER
        .get_or_init(|| {
            farwing_net::tls::init();
            let mut roots = rustls::RootCertStore::empty();
            for cert in CertificateDer::pem_slice_iter(crate::net::roots().as_bytes()) {
                let cert = cert.ok()?;
                roots.add(cert).ok()?;
            }
            WebPkiServerVerifier::builder(Arc::new(roots)).build().ok()
        })
        .clone()
}

#[derive(Debug)]
struct Recorder {
    captured: Arc<Mutex<Option<(Vec<u8>, bool)>>>,
    webpki: Option<Arc<WebPkiServerVerifier>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Recorder {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let trusted = self
            .webpki
            .as_ref()
            .is_some_and(|v| v.verify_server_cert(leaf, chain, name, ocsp, now).is_ok());
        *self
            .captured
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((leaf.as_ref().to_vec(), trusted));
        // Inspection only: the probe never sends application data.
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            signed,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signed,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Port of a canonical `https://...` origin (443 when omitted). Pure helper
/// because `ServerConfig.origin` is private upstream.
pub(crate) fn origin_port(origin: &str) -> u16 {
    let rest = origin.strip_prefix("https://").unwrap_or(origin);
    if let Some(bracket) = rest.find(']') {
        return rest[bracket + 1..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(443);
    }
    rest.rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(443)
}

/// Connect over TLS and report the server's leaf certificate. Works with
/// self-signed and untrusted certificates without pinning them, and aborts on
/// `cancel` or after 10s per network phase.
pub(crate) async fn probe_server_cert(
    address: &str,
    cancel: &CancellationToken,
) -> Result<ServerCertInfo, CertProbeError> {
    let config =
        ServerConfig::new(address, None, None).map_err(|_| CertProbeError::InvalidAddress)?;
    farwing_net::tls::init();
    let provider = rustls::crypto::CryptoProvider::get_default()
        .cloned()
        .ok_or_else(|| CertProbeError::Handshake("TLS crypto provider missing".to_owned()))?;
    let captured = Arc::new(Mutex::new(None));
    let recorder = Arc::new(Recorder {
        captured: Arc::clone(&captured),
        webpki: mozilla_webpki(),
        provider: Arc::clone(&provider),
    });
    let mut tls = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(recorder)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];

    let origin = config.origin().to_owned();
    let host = config.host().trim_matches(['[', ']']).to_owned();
    let port = origin_port(&origin);
    let tcp = tokio::select! {
        _ = cancel.cancelled() => return Err(CertProbeError::Cancelled),
        result = tokio::time::timeout(PROBE_TIMEOUT, async {
            let addresses = tokio::net::lookup_host((host.as_str(), port))
                .await?
                .collect::<Vec<_>>();
            farwing_net::dial::connect(&addresses).await
        }) => match result {
            Err(_) => return Err(CertProbeError::Timeout),
            Ok(Err(error)) => return Err(CertProbeError::Connect(error.kind())),
            Ok(Ok(stream)) => stream,
        },
    };

    let server_name = ServerName::try_from(host).map_err(|_| CertProbeError::InvalidAddress)?;
    let connect_tls = TlsConnector::from(Arc::new(tls)).connect(server_name, tcp);
    tokio::select! {
        _ = cancel.cancelled() => return Err(CertProbeError::Cancelled),
        result = tokio::time::timeout(PROBE_TIMEOUT, connect_tls) => {
            let stream = match result {
                Err(_) => return Err(CertProbeError::Timeout),
                Ok(Err(error)) => return Err(CertProbeError::Handshake(error.to_string())),
                Ok(Ok(stream)) => stream,
            };
            drop(stream);
        },
    }

    let (der, trusted) = captured
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or(CertProbeError::CertificateParse)?;
    let (_, cert) =
        x509_parser::parse_x509_certificate(&der).map_err(|_| CertProbeError::CertificateParse)?;
    let sha256: String = Sha256::digest(&der)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(ServerCertInfo {
        origin,
        sha256,
        subject: cert.subject().to_string(),
        issuer: cert.issuer().to_string(),
        not_before_unix: cert.validity().not_before.timestamp(),
        not_after_unix: cert.validity().not_after.timestamp(),
        trusted_by_system: trusted,
    })
}

/// True when a `reqwest::Error` chain contains a rustls certificate-verification
/// error (`rustls::Error::InvalidCertificate`). Pure type inspection.
pub(crate) fn is_rustls_certificate_error(error: &reqwest::Error) -> bool {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = next {
        let rustls_err = current.downcast_ref::<rustls::Error>().or_else(|| {
            current
                .downcast_ref::<std::io::Error>()
                .and_then(|io| io.get_ref())
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        });
        if let Some(rustls::Error::InvalidCertificate(_)) = rustls_err {
            return true;
        }
        next = current.source();
    }
    false
}

/// Walk an anyhow error chain for a `reqwest::Error` and report its TLS
/// certificate failure or timeout flags.
pub(crate) fn classify_reqwest_failure(error: &anyhow::Error) -> Option<ReqwestFailure> {
    let req = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<reqwest::Error>())?;
    if req.is_timeout() {
        return Some(ReqwestFailure::Timeout);
    }
    if is_rustls_certificate_error(req) {
        return Some(ReqwestFailure::Certificate);
    }
    if req.is_connect() {
        let mut next: Option<&(dyn std::error::Error + 'static)> = Some(req);
        while let Some(current) = next {
            if let Some(io) = current.downcast_ref::<std::io::Error>()
                && io.kind() != std::io::ErrorKind::Other
            {
                return Some(ReqwestFailure::Connect(io.kind()));
            }
            next = current.source();
        }
        return Some(ReqwestFailure::Connect(
            std::io::ErrorKind::ConnectionRefused,
        ));
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReqwestFailure {
    Timeout,
    Certificate,
    Connect(std::io::ErrorKind),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_origin_normalizes_scheme_host_default_port_and_path() {
        for input in [
            "example.com",
            "EXAMPLE.com",
            "https://Example.COM:443/",
            "https://example.com:443/some/path?q=1#frag",
            "  example.com:443  ",
        ] {
            assert_eq!(
                canonical_origin(input).unwrap(),
                "https://example.com",
                "{input}"
            );
        }
        assert_eq!(
            canonical_origin("example.com:8443").unwrap(),
            "https://example.com:8443"
        );
        assert_eq!(
            canonical_origin("[::1]:8443").unwrap(),
            "https://[::1]:8443"
        );
        assert_eq!(
            canonical_origin("https://[2001:db8::1]/").unwrap(),
            "https://[2001:db8::1]"
        );
        for bad in [
            "http://example.com",
            "ws://example.com",
            "https://user:pw@example.com",
            "https://",
            "",
            "   ",
        ] {
            assert!(canonical_origin(bad).is_err(), "{bad} must be rejected");
        }
    }

    #[test]
    fn fingerprint_format_and_date_helpers() {
        let raw = "ab".repeat(32);
        assert_eq!(normalize_sha256(&raw).as_deref(), Some(raw.as_str()));
        let upper_colon = ("AB:".repeat(31)) + "AB";
        assert_eq!(
            normalize_sha256(&upper_colon).as_deref(),
            Some(raw.as_str())
        );
        assert!(same_fingerprint(&raw, &upper_colon));
        assert!(!same_fingerprint(&raw, &("cd".repeat(32))));
        assert_eq!(normalize_sha256("abcd"), None);
        assert_eq!(format_fingerprint(&raw), vec!["ab"; 32].join(":"));
        assert_eq!(format_unix_date(0), "1970-01-01");
        assert_eq!(format_unix_date(951_782_400), "2000-02-29");
        assert_eq!(format_unix_minutes(0), "1970-01-01 00:00");
        assert_eq!(origin_port("https://example.com"), 443);
        assert_eq!(origin_port("https://example.com:8443"), 8443);
        assert_eq!(origin_port("https://[::1]:9443"), 9443);
        assert_eq!(origin_port("https://[::1]"), 443);
    }
}
