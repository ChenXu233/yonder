//! TLS and ICE settings for direct sessions accepted by a host.
use crate::i18n::t;
use anyhow::{Context, Result};
use std::sync::Arc;

/// Server configuration with a self-signed certificate, created once per
/// process. The certificate is not trusted by anyone: the handshake proofs
/// authenticate the devices.
pub fn server_tls() -> Result<Arc<rustls::ServerConfig>> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ServerConfig>> = std::sync::OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    farwing_net::tls::init();
    let certified = rcgen::generate_simple_self_signed(vec!["farwing.direct".to_owned()])
        .context(t().session.direct_certificate_failed)?;
    let certificate = certified.cert.der().clone();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
        certified.key_pair.serialize_der(),
    ));
    let mut config =
        rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .context(t().session.direct_tls_config_failed)?;
    config.alpn_protocols = vec![super::ALPN.to_vec()];
    Ok(Arc::clone(CONFIG.get_or_init(|| Arc::new(config))))
}

// ------------------------------------------------------- per-session state

tokio::task_local! {
    /// The UDP port range of the direct session being prepared on this task.
    static SESSION_PORTS: (u16, u16);
}

/// Run `future` (a host session's preparation) with the UDP ports of a
/// direct session, so its ICE agent binds there (§12.3).
pub async fn with_session_ports<F: std::future::Future>(
    ports: Option<(u16, u16)>,
    future: F,
) -> F::Output {
    match ports {
        Some(ports) => SESSION_PORTS.scope(ports, future).await,
        None => future.await,
    }
}

/// Apply the direct-session UDP ports of the current task, if any.
pub fn apply_session_ports(settings: &mut webrtc::api::setting_engine::SettingEngine) {
    let Ok((first, last)) = SESSION_PORTS.try_with(|ports| *ports) else {
        return;
    };
    // Every direct session shares the one UDP port (`UDP_PORTS`).
    match webrtc::ice::udp_network::EphemeralUDP::shared(first) {
        Ok(range) => {
            settings.set_udp_network(webrtc::ice::udp_network::UDPNetwork::Ephemeral(range));
            // ICE-TCP would take the same range and could shadow the endpoint
            // port on an interface address; a direct session is UDP only.
            settings.set_network_types(vec![
                webrtc::ice::network_type::NetworkType::Udp4,
                webrtc::ice::network_type::NetworkType::Udp6,
            ]);
            tracing::debug!(first, last, "direct session ICE ports");
        }
        Err(error) => tracing::warn!(%error, "direct session ICE ports rejected"),
    }
}
