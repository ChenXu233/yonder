//! A host's offer/answer exchange, ICE generations and selected network route.
#[cfg(all(test, feature = "controller"))]
mod tests;

use crate::i18n::t;
use crate::media::audio::encoder;
use crate::media::capture::Screen;
use crate::media::desktop_tracks;
use crate::media::publish::{VideoConfig, format, parameters};
use anyhow::Result;
use farwing_net::rtc::ConnectionCore;
use farwing_net::send::Transport;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;
use webrtc::{
    ice_transport::{ice_candidate::RTCIceCandidateInit, ice_server::RTCIceServer},
    peer_connection::{
        configuration::RTCConfiguration, policy::ice_transport_policy::RTCIceTransportPolicy,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::rtp_sender::RTCRtpSender,
};

#[derive(Default)]
struct RemoteIce {
    current: std::collections::HashSet<String>,
    retired: std::collections::HashSet<String>,
    pending: std::collections::VecDeque<RTCIceCandidateInit>,
}

pub fn initial_bounds(initial: VideoConfig, screen: Option<&Screen>) -> parameters::Bounds {
    let initial_target = match initial.quality {
        parameters::Quality::Auto => parameters::Target::Tier(initial.auto_tier),
        parameters::Quality::Tier(tier) => parameters::Target::Tier(tier),
        parameters::Quality::Custom => parameters::Target::Custom {
            bps: initial.bitrate,
        },
        // The first picture is the original one until the capture
        // worker sees a direct LAN path.
        parameters::Quality::Lossless => {
            parameters::Target::Tier(crate::media::geometry::Tier::P2160)
        }
    };
    let initial_fps = initial
        .fps
        .min(screen.as_ref().map_or(144, |s| s.fps))
        .max(1);
    let size = screen.as_ref().map_or((0, 0), |s| (s.width, s.height));
    if screen.is_none() {
        parameters::Bounds {
            reservation: 0,
            maximum: 0,
            initial: 0,
            probe: 0,
        }
    } else if initial.quality == parameters::Quality::Auto {
        parameters::automatic(
            initial.format,
            initial.auto_tier,
            crate::media::geometry::fit_size(size.0, size.1, initial.maximum),
            initial_fps,
            true,
            crate::media::geometry::Tier::P2160,
        )
    } else {
        parameters::fixed(
            initial.format,
            initial_target,
            crate::media::geometry::fit_size(size.0, size.1, initial.maximum),
            initial_fps,
        )
    }
}

pub struct Connection {
    pub core: ConnectionCore,
    remote_ice: tokio::sync::Mutex<RemoteIce>,
    ice_servers: std::sync::Mutex<Vec<RTCIceServer>>,
    relay_only: AtomicBool,
}

impl Connection {
    pub async fn open(
        transport: &Transport,
        initial: Option<&Screen>,
        negotiated: &format::Negotiated,
        nat_config: farwing_net::nat::Config,
        ice_servers: Vec<RTCIceServer>,
        relay: bool,
    ) -> Result<(Self, mpsc::UnboundedReceiver<RTCIceCandidateInit>)> {
        Self::open_with(
            transport,
            initial,
            negotiated,
            nat_config,
            ice_servers,
            relay,
            crate::transport::direct::listener::apply_session_ports,
        )
        .await
    }

    async fn open_with(
        transport: &Transport,
        initial: Option<&Screen>,
        negotiated: &format::Negotiated,
        nat_config: farwing_net::nat::Config,
        ice_servers: Vec<RTCIceServer>,
        relay: bool,
        configure: impl FnOnce(&mut webrtc::api::setting_engine::SettingEngine),
    ) -> Result<(Self, mpsc::UnboundedReceiver<RTCIceCandidateInit>)> {
        // Only the codecs this host can encode, so the viewer picks one of
        // them; a session without a picture yet takes every one.
        let av1_444 = negotiated.choices.iter().any(|c| {
            c.capability.format.codec == format::Codec::Av1 && c.capability.format.chroma == 3
        });
        let (media, registry, mut settings) = farwing_net::rtc::uplink::sender_media(
            transport,
            nat_config.aggressive_punching,
            |codec| {
                initial.is_none()
                    || match codec.mime_type {
                        "video/H265" => negotiated.supports_codec(format::Codec::H265),
                        "video/AV1" => {
                            negotiated.supports_codec(format::Codec::Av1)
                                && (av1_444 || !codec.fmtp.starts_with("profile=1"))
                        }
                        _ => true,
                    }
            },
        )?;
        configure(&mut settings);
        let core = ConnectionCore::new(
            media,
            registry,
            settings,
            RTCConfiguration {
                ice_servers: ice_servers.clone(),
                ice_transport_policy: if relay {
                    RTCIceTransportPolicy::Relay
                } else {
                    RTCIceTransportPolicy::All
                },
                ..Default::default()
            },
            nat_config,
        )
        .await?;

        let (candidate_tx, candidates) = mpsc::unbounded_channel();
        core.on_local_candidate(move |candidate| {
            if let Some(candidate) = candidate {
                let _ = candidate_tx.send(candidate);
            }
        });

        Ok((
            Self {
                core,
                remote_ice: Default::default(),
                ice_servers: std::sync::Mutex::new(ice_servers),
                relay_only: AtomicBool::new(relay),
            },
            candidates,
        ))
    }

    /// The server's relays anew (its relay restarted): the controller's ICE
    /// restart applies them.
    pub fn renew_ice_servers(&self, servers: Vec<RTCIceServer>) {
        *self
            .ice_servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = servers;
    }

    async fn restart_network(&self, network_type: u8) -> Result<()> {
        let relay = match network_type {
            farwing_protocol::realtime::network::RELAY => true,
            farwing_protocol::realtime::network::ALL => false,
            _ => anyhow::bail!("invalid ICE network type {network_type}"),
        };
        let mut servers = self
            .ice_servers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if relay {
            // Every relay transport; the controlling side measures which.
            for server in &mut servers {
                server
                    .urls
                    .retain(|url| url.to_ascii_lowercase().starts_with("turn"));
            }
            servers.retain(|server| !server.urls.is_empty());
        }
        let policy = if relay {
            RTCIceTransportPolicy::Relay
        } else {
            RTCIceTransportPolicy::All
        };
        self.core.configure_ice(servers, policy).await?;
        self.relay_only.store(relay, Ordering::Release);
        tracing::info!(network_type, relay, "host ICE restart policy applied");
        Ok(())
    }
    pub async fn local_candidate(
        &self,
        mut candidate: RTCIceCandidateInit,
    ) -> Option<RTCIceCandidateInit> {
        if candidate.candidate.is_empty() {
            return None;
        }
        if self.relay_only.load(Ordering::Acquire)
            && !candidate
                .candidate
                .to_ascii_lowercase()
                .contains(" typ relay")
        {
            return None;
        }
        let sdp = self.core.connection.local_description().await?.sdp;
        if candidate
            .username_fragment
            .as_ref()
            .is_some_and(|fragment| {
                !sdp.lines()
                    .filter_map(|line| line.strip_prefix("a=ice-ufrag:"))
                    .any(|f| f == fragment)
            })
        {
            return None;
        }
        if candidate.sdp_mid.as_ref().is_none_or(String::is_empty) {
            let index = usize::from(candidate.sdp_mline_index.unwrap_or(0));
            candidate.sdp_mid = sdp
                .split("m=")
                .skip(1)
                .nth(index)
                .and_then(|media| media.lines().find_map(|line| line.strip_prefix("a=mid:")))
                .map(str::to_owned);
        }
        Some(candidate)
    }
    pub async fn answer(
        &self,
        sdp: String,
        restart: bool,
        network_type: u8,
        receiver: &farwing_net::fct::ControlReceiver,
        active: impl FnOnce() -> bool,
    ) -> Result<(String, Option<encoder::Config>)> {
        tracing::info!(sdp_bytes = sdp.len(), "host received video offer");
        let mixed_kcp = farwing_net::rtc::negotiation::negotiated_mixed_kcp_version(&sdp)?;
        let fragments: std::collections::HashSet<String> = sdp
            .lines()
            .filter_map(|l| l.strip_prefix("a=ice-ufrag:"))
            .map(str::to_owned)
            .collect();
        anyhow::ensure!(
            !fragments.is_empty(),
            "{}",
            t().features.peer_sdp_missing_ice
        );
        let description = RTCSessionDescription::offer(sdp)?;
        let offer_sdp = description.sdp.clone();
        let audio_config = encoder::remote_config(&description)?;
        if restart {
            if let Err(error) = self.restart_network(network_type).await {
                // A SetConfig failure is logged; the live peer is retained.
                tracing::warn!(%error,network_type,"host ICE restart policy rejected; retaining active configuration");
            }
        }
        let mut ice = self.remote_ice.lock().await;
        self.core
            .connection
            .set_remote_description(description)
            .await?;
        self.core.remote_description_installed(&offer_sdp).await;
        let previous = std::mem::replace(&mut ice.current, fragments);
        for fragment in previous {
            if !ice.current.contains(&fragment) {
                ice.retired.insert(fragment);
            }
        }
        let mut pending = std::mem::take(&mut ice.pending);
        while let Some(candidate) = pending.pop_front() {
            if candidate
                .username_fragment
                .as_ref()
                .is_none_or(|f| ice.current.contains(f))
            {
                if let Err(error) = self.core.add_remote_candidate(candidate).await {
                    // A rejected candidate is local to that candidate,
                    // including when it arrived before the offer. Keep answering.
                    tracing::debug!(%error, "discarded queued host ICE candidate; SDP negotiation retained");
                }
            } else if candidate
                .username_fragment
                .as_ref()
                .is_some_and(|f| !ice.retired.contains(f))
            {
                ice.pending.push_back(candidate);
            }
        }
        drop(ice);
        let sdp = self
            .core
            .answer(&desktop_tracks::answer_streams(), mixed_kcp)
            .await?;
        anyhow::ensure!(active(), "{}", t().features.peer_session_cancelled);
        self.core.activate_control(mixed_kcp, receiver.clone())?;
        Ok((sdp, audio_config))
    }
    pub async fn add_candidate(&self, mut candidate: RTCIceCandidateInit) -> Result<()> {
        candidate.username_fragment = candidate.effective_username_fragment();
        let mut ice = self.remote_ice.lock().await;
        if candidate
            .username_fragment
            .as_ref()
            .is_some_and(|f| ice.retired.contains(f))
        {
            return Ok(());
        }
        if ice.current.is_empty()
            || candidate
                .username_fragment
                .as_ref()
                .is_some_and(|f| !ice.current.contains(f))
        {
            anyhow::ensure!(
                ice.pending.len() < 256,
                "{}",
                t().features.peer_too_many_pending_candidates
            );
            ice.pending.push_back(candidate);
            return Ok(());
        }
        self.core.add_remote_candidate(candidate).await
    }
}

pub fn bind_route(
    sender: &RTCRtpSender,
    transport: &Transport,
    interface_mtu: impl Fn(std::net::IpAddr) -> Option<u32> + Send + Sync + 'static,
) {
    let route_transport = transport.clone();
    sender
        .transport()
        .ice_transport()
        .on_selected_candidate_pair_change(Box::new(move |pair| {
            let route = farwing_net::rtc::connection_route(
                pair.local.typ,
                &pair.local.address,
                pair.remote.typ,
                &pair.remote.address,
            );
            let mtu = super::path_mtu(route, || {
                pair.local.address.parse().ok().and_then(&interface_mtu)
            });
            tracing::info!(local_type=?pair.local.typ, remote_type=?pair.remote.typ,
                    local_relay_protocol=%pair.local.relay_protocol,
                    remote_relay_protocol=%pair.remote.relay_protocol,
                    route, mtu, "host selected transport path");
            route_transport.route_changed();
            route_transport.selected_route(route);
            let transport = route_transport.clone();
            Box::pin(async move {
                let ip = if pair
                    .local
                    .address
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_ipv6())
                {
                    40
                } else {
                    20
                };
                let network = ip
                    + if pair.local.protocol
                        == webrtc::ice_transport::ice_protocol::RTCIceProtocol::Tcp
                    {
                        20
                    } else {
                        8
                    };
                transport.route(network, mtu);
            })
        }));
}
