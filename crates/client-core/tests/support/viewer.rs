//! A loopback frontend for the shared controller, without an account or devices.
use anyhow::{Result, bail};
use farwing_client_core::account::api::RealtimeTicket;
use farwing_client_core::features::stream_control::controller::handle::{
    ControlEndpoints, StreamControlHandle,
};
use farwing_client_core::media::{ConnectionMediaProfile, LocalDisplayInfo, TransportChoice};
use farwing_client_core::protocol::peer::{self, feature};
use farwing_client_core::session::controller::{
    channels,
    connection::{ConnectionPeer, Connections, MediaSupport},
    peer::SessionPeer,
};
use farwing_client_core::session::signal::{SignalSession, driver::NetworkEvents};
use farwing_client_core::transport::direct::client::{HostHistory, HostRecord};
use farwing_net::rtc::{ConnectionCore, controller::ControllerPeer};
use farwing_protocol::realtime::IceServer;
use farwing_protocol::session::{Codec, Decoder};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use tokio_util::sync::CancellationToken;

pub fn h264() -> Decoder {
    Decoder {
        codec: Codec::H264,
        chroma444: false,
        bit10: false,
        width: 1280,
        height: 720,
        hardware: false,
        av1_visible_size: true,
    }
}

struct NoHistory;

impl HostHistory for NoHistory {
    fn note_host_trust(&self, _: &str, _: bool) {}
    fn remember_host(&self, _: HostRecord<'_>) {}
}

pub struct LoopbackPeer(SessionPeer);

impl AsRef<SessionPeer> for LoopbackPeer {
    fn as_ref(&self) -> &SessionPeer {
        &self.0
    }
}

impl ConnectionPeer for LoopbackPeer {
    fn sessions() -> &'static Connections<Self> {
        static POOL: LazyLock<Connections<LoopbackPeer>> = LazyLock::new(Connections::default);
        &POOL
    }
    fn data_dir() -> Result<PathBuf> {
        bail!("loopback has no profile")
    }
    fn local_display() -> Result<LocalDisplayInfo> {
        Ok(LocalDisplayInfo::FALLBACK)
    }
    fn history() -> impl HostHistory + Send + Sync {
        NoHistory
    }
    fn network_events() -> impl NetworkEvents<Path: Sync> + 'static {
        super::Network(Arc::default())
    }
    fn aggressive_punching() -> bool {
        false
    }
    async fn connect_signal(_: RealtimeTicket, _: &CancellationToken) -> Result<SignalSession> {
        bail!("loopback has no server")
    }
    fn media_support(_: ConnectionMediaProfile, _: bool) -> Result<MediaSupport> {
        Ok(MediaSupport {
            decoders: vec![h264()],
            display_hdr: false,
            e2ee_only: false,
        })
    }
    async fn create(
        _: Vec<IceServer>,
        _: TransportChoice,
        profile: ConnectionMediaProfile,
    ) -> Result<Self> {
        let rtc = ControllerPeer::loopback().await?;
        let peer = SessionPeer::bind(rtc, async move |core: &ConnectionCore, performance| {
            let mut channels = core.open_channels().await?;
            // Leave the port tunnel unbound so a file session cannot depend on it.
            channels.retain(|ch| ch.label() != peer::channel::TUNNEL);
            let (control, messages, replies) = StreamControlHandle::new(
                profile,
                performance,
                ControlEndpoints::watching(),
                peer::hello(&[feature::FILES]),
            );
            Ok(channels::bind(
                core,
                channels,
                control,
                messages,
                replies,
                Arc::new(()),
            ))
        })
        .await?;
        Ok(Self(peer))
    }
}
