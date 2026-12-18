//! Windows account and device ownership for shared viewing sessions.
use crate::account::client::AuthenticatedClient;
use crate::features::remote_upgrade::RemoteUpgrade;
use crate::session::presence::{ActivePresence, PresenceEvent, PresenceMode};
use anyhow::Result;
pub(crate) use farwing_client_core::session::controller::viewing::{
    Presentation, SwitchRequest, VideoPlayer, ViewerTarget, ViewingRequest,
    run_viewer_connection_owner,
};
use farwing_client_core::session::controller::viewing::{Upgrade, ViewerClient};
use farwing_client_core::transport::direct::LocalDevice;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

impl ViewerClient for AuthenticatedClient {
    fn from_saved_session() -> Result<Self> {
        AuthenticatedClient::from_saved_session()
    }

    fn guest_with_runtime() -> Result<Self> {
        AuthenticatedClient::guest_with_runtime()
    }

    fn local_device() -> Result<LocalDevice> {
        crate::transport::direct::local_device()
    }

    async fn close(&self) {
        AuthenticatedClient::close(self).await
    }

    async fn run_presence(self: Arc<Self>, stop: CancellationToken, cancel: CancellationToken) {
        let ended = self.ended();
        let presence = ActivePresence::start_account(self, PresenceMode::current());
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                biased;
                _ = ended.cancelled() => {
                    cancel.cancel();
                    break;
                },
                _ = stop.cancelled() => break,
                _ = cancel.cancelled() => break,
                _ = tick.tick() => {
                    while let Ok(event) = presence.events.try_recv() {
                        if let PresenceEvent::Warning(message) = event {
                            tracing::warn!(%message, "standalone device presence");
                        }
                    }
                }
            }
        }
        presence.close().await;
    }

    fn remote_upgrade(peer: &Self::Peer) -> Option<Box<dyn Upgrade>> {
        let upgrade = peer.stream_control_handle().remote_upgrade()?;
        Some(Box::new(upgrade))
    }
}

impl Upgrade for RemoteUpgrade {
    fn wait_for_disconnect_grace(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(RemoteUpgrade::wait_for_disconnect_grace(self))
    }

    fn started_at(&self) -> Option<Instant> {
        RemoteUpgrade::started_at(self)
    }

    fn retire(&self) {
        RemoteUpgrade::retire(self)
    }
}
