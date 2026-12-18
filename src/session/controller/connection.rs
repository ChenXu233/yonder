//! Wire this profile's credentials, sockets and native endpoints into core.
use super::{
    ConnectionProgressReporter, ConnectionSummary, ControllerConnection, SESSIONS, channels,
};
use crate::account::api::RealtimeTicket;
use crate::account::client::{AuthenticatedClient, ProfileDevice};
use crate::media::{
    ConnectionMediaOptions, ConnectionMediaProfile, LocalDisplayInfo, TransportChoice,
};
use crate::platform::network::ConnectionEvents;
use crate::transport::rtc::NativePeer;
use crate::transport::signal::{SignalRole, SignalSession};
use anyhow::Result;
use farwing_client_core::account::client::AccountSession;
use farwing_client_core::session::controller::{
    connection::{ConnectionPeer, Connections, MediaSupport, ServiceClient},
    peer::SessionPeer,
    resolve::{ResolvedConnection, resolve_connection_with_client},
};
use farwing_client_core::session::signal::driver::NetworkEvents;
use farwing_client_core::transport::direct::client::HostHistory;
use farwing_protocol::realtime::IceServer;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

impl ServiceClient for AuthenticatedClient {
    type Device = ProfileDevice;
    type Peer = NativePeer;

    fn account(&self) -> &AccountSession<ProfileDevice> {
        self
    }
}

impl AsRef<SessionPeer> for NativePeer {
    fn as_ref(&self) -> &SessionPeer {
        self
    }
}

impl ConnectionPeer for NativePeer {
    fn sessions() -> &'static Connections<Self> {
        &SESSIONS
    }

    fn data_dir() -> Result<PathBuf> {
        crate::product::local_data_dir()
    }

    fn local_display() -> Result<LocalDisplayInfo> {
        crate::media::detect_local_display()
    }

    fn history() -> impl HostHistory + Send + Sync {
        crate::transport::direct::client::ProfileHistory
    }

    fn network_events() -> impl NetworkEvents<Path: Sync> + 'static {
        ConnectionEvents::new()
    }

    fn aggressive_punching() -> bool {
        crate::transport::nat::settings::load().aggressive_punching
    }

    async fn connect_signal(
        room: RealtimeTicket,
        cancel: &CancellationToken,
    ) -> Result<crate::transport::signal::Session> {
        SignalSession::connect_cancellable(room, SignalRole::Controller, cancel)
            .await
            .map(SignalSession::into_shared)
    }

    async fn create(
        servers: Vec<IceServer>,
        transport: TransportChoice,
        profile: ConnectionMediaProfile,
    ) -> Result<Self> {
        channels::connect(servers, transport, profile).await
    }

    fn media_support(profile: ConnectionMediaProfile, hdr_requested: bool) -> Result<MediaSupport> {
        Ok(MediaSupport {
            decoders: crate::media::decoder::detect_native_decoder_support(profile)?,
            display_hdr: hdr_requested && crate::platform::display_hdr::any_hdr(),
            e2ee_only: crate::transport::nat::settings::current().e2ee_only,
        })
    }

    fn attach_upgrade(&self, target: farwing_protocol::Platform, cancel: &CancellationToken) {
        if target == farwing_protocol::Platform::Windows {
            self.stream_control_handle()
                .set_remote_upgrade(crate::features::remote_upgrade::RemoteUpgrade::new(cancel));
        }
    }
}

pub async fn connect_saved_alias(
    alias: &str,
    options: ConnectionMediaOptions,
) -> Result<(ControllerConnection, ConnectionSummary)> {
    connect_saved_alias_with_progress(alias, options, None).await
}

pub async fn connect_saved_alias_with_progress(
    alias: &str,
    options: ConnectionMediaOptions,
    reporter: Option<&ConnectionProgressReporter>,
) -> Result<(ControllerConnection, ConnectionSummary)> {
    let mut resolved = resolve_saved_connection(alias, options, reporter).await?;
    let mut retries = 0;
    let connection = resolved
        .connect(reporter, &CancellationToken::new(), &mut retries)
        .await;
    resolved.client.close().await;
    Ok((connection?, resolved.summary))
}

async fn resolve_saved_connection(
    alias: &str,
    options: ConnectionMediaOptions,
    reporter: Option<&ConnectionProgressReporter>,
) -> Result<ResolvedConnection<AuthenticatedClient>> {
    let client = Arc::new(AuthenticatedClient::from_saved_session()?);
    let result =
        resolve_connection_with_client(Arc::clone(&client), alias, options, reporter, None).await;
    if result.is_err() {
        client.close().await;
    }
    result
}
