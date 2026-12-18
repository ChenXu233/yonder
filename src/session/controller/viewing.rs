//! Windows account and device ownership for shared viewing sessions.
use crate::account::client::AuthenticatedClient;
use crate::session::presence::{ActivePresence, PresenceEvent, PresenceMode};
use anyhow::Result;
use farwing_client_core::session::controller::viewing::ViewerClient;
pub(crate) use farwing_client_core::session::controller::viewing::{
    Presentation, SwitchRequest, VideoPlayer, ViewerTarget, ViewingRequest,
    run_viewer_connection_owner,
};
use farwing_client_core::transport::direct::LocalDevice;
use std::sync::Arc;
use std::time::Duration;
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
}
