//! Application bindings for the portable controller signaling loop.
use super::{ControlSessionInfo, SignalSession};
use crate::platform::network::{ConnectionEvents, Fingerprint};
use crate::transport::rtc::NativePeer;
use anyhow::Result;
use farwing_client_core::features::network_control::NetworkControl;
use farwing_client_core::media::audio::encoder::Config;
use farwing_client_core::session::controller::peer::SessionPeer;
pub(crate) use farwing_client_core::session::signal::driver::NegotiationEvent;
use farwing_client_core::session::signal::driver::{ControllerEndpoint, NetworkEvents};
use farwing_client_core::session::signal::ice::NetworkEvent;
use farwing_net::fct::ControlReceiver;
use farwing_net::rtc::controller::ControllerPeer;
use std::sync::Arc;
use tokio::sync::oneshot;

impl NetworkEvents for ConnectionEvents {
    type Path = Option<Fingerprint>;

    fn path(&self) -> Self::Path {
        self.path()
    }

    async fn next(&mut self) -> NetworkEvent {
        self.next().await
    }
}

// The shared peer is the endpoint. Each method names its one there, so that
// a missing one fails to compile here instead of calling itself.
impl ControllerEndpoint for NativePeer {
    fn rtc(&self) -> &ControllerPeer {
        <SessionPeer as ControllerEndpoint>::rtc(self)
    }

    fn network_control(&self) -> NetworkControl {
        <SessionPeer as ControllerEndpoint>::network_control(self)
    }

    fn control_receiver(&self) -> ControlReceiver {
        <SessionPeer as ControllerEndpoint>::control_receiver(self)
    }

    fn configure_microphone(&self, config: Option<Config>) {
        <SessionPeer as ControllerEndpoint>::configure_microphone(self, config)
    }

    fn set_server_budget(&self, kbps: u32) {
        <SessionPeer as ControllerEndpoint>::set_server_budget(self, kbps)
    }

    fn media_counts(&self) -> Option<(u64, u64, u64)> {
        <SessionPeer as ControllerEndpoint>::media_counts(self)
    }

    async fn retire_input(&self) {
        <SessionPeer as ControllerEndpoint>::retire_input(self).await
    }

    async fn close(&self) -> Result<()> {
        <SessionPeer as ControllerEndpoint>::close(self).await
    }
}

impl SignalSession {
    pub(crate) async fn keep_alive(
        self,
        shutdown: oneshot::Receiver<()>,
        peer: Arc<NativePeer>,
        info: ControlSessionInfo,
    ) -> Result<()> {
        self.0
            .run_controller(&*peer, info, ConnectionEvents::new(), shutdown)
            .await
    }
}
