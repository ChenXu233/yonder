//! Reserve before yielding to the host driver. The participant owns a layout
//! reference until media setup fails or a running peer accepts it.
use super::{Incoming, Preparation};
use crate::features::host::{
    forwarding::Subscription,
    input::Access as _,
    screens::{self, Access as _, Deferred, Layout as _},
};
use crate::media::{
    capture::Screen,
    publish::{EncodingSettings, VideoConfig, format::Negotiated},
};
use anyhow::Result;
use farwing_net::rtc::controller::rtc_ice_servers;
use farwing_protocol::api::DirectRecord;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use webrtc::ice_transport::ice_server::RTCIceServer;

type Lease<B> = <<B as Backend>::Screens as screens::Backend>::Lease;
type Layout<B> = <<B as Backend>::Screens as screens::Backend>::Layout;

pub trait Backend: super::Backend {
    type Screens: screens::Backend;
    type Owner: Send + 'static;

    fn encoding_settings(&self) -> EncodingSettings;
    fn reserve(authorization: &Lease<Self>) -> Result<Self::Owner>;
    fn bind(
        owner: &Self::Owner,
        incoming: &Incoming,
        direct: Option<DirectRecord>,
        cancel: CancellationToken,
    ) -> Lease<Self>;
    fn attach(layout: &Arc<Layout<Self>>) -> Option<Arc<Layout<Self>>>;
    fn create_layout(authorization: &Lease<Self>, device: &str) -> Result<Arc<Layout<Self>>>;
    fn warm_up(adapters: [u64; 2]);
    fn prepare_delay() -> Option<Duration> {
        None
    }
    fn start(start: Start<Self>) -> impl Future<Output = Result<Self::Peer>> + Send;
}

/// Connection inputs for both eager and deferred media.
pub struct Start<B: Backend> {
    pub screen: Option<Screen>,
    pub owner: B::Owner,
    pub cancel: CancellationToken,
    pub displays: Arc<Layout<B>>,
    pub servers: Vec<RTCIceServer>,
    pub relay: bool,
    pub config: VideoConfig,
    pub stream: farwing_protocol::session::StreamSettings,
    pub negotiated: Arc<Negotiated>,
    pub deferred: Option<Deferred>,
    pub data_only: bool,
    pub forwarding: Option<Subscription<B>>,
    pub camera_only: bool,
}

pub fn prepare<B: Backend>(
    client: &B,
    authorization: &Lease<B>,
    request: Preparation<'_>,
    layout: &mut Option<Arc<Layout<B>>>,
) -> Result<impl Future<Output = Result<B::Peer>> + Send + 'static + use<B>> {
    let incoming = request.incoming;
    let encoding_settings = client.encoding_settings();
    let servers = rtc_ice_servers(&incoming.ice_servers);
    let owner = B::reserve(authorization)?;
    let cancel = request.cancel;
    let lease = B::bind(
        &owner,
        incoming,
        request
            .direct
            .then(|| incoming.direct_record(chrono::Utc::now().timestamp())),
        cancel.clone(),
    );
    let options = incoming.options.clone();
    let prepare_desktop = incoming.attempt.prepare_desktop();
    let camera_only = incoming.attempt.camera_only();
    let data_only = options.data_only();
    // Layout ownership outlives the first participant. Use its host-wide authorization.
    let displays = match layout.as_ref().and_then(B::attach) {
        Some(displays) => displays,
        None => {
            let displays = B::create_layout(authorization, &options.device_id)?;
            *layout = Some(displays.clone());
            displays
        }
    };
    let relay = incoming.attempt.force_relay;
    let forwarding = request.forwarding.map(|allowed| Subscription {
        client: client.clone(),
        session_id: incoming.attempt.session_id().to_owned(),
        allowed,
        e2ee_only: options.e2ee_only,
    });
    Ok(async move {
        let preparation_started = Instant::now();
        let result = async {
            let mut display_ms = 0;
            let mut media_ms = 0;
            let (screen, config, negotiated, deferred) = if !prepare_desktop {
                (
                    None,
                    VideoConfig {
                        capturing: false,
                        sending: false,
                        ..Default::default()
                    },
                    Arc::new(Negotiated::deferred()),
                    Some(Deferred {
                        options: options.for_desktop(),
                        encoding: encoding_settings,
                    }),
                )
            } else {
                if let Some(delay) = B::prepare_delay() {
                    tokio::time::sleep(delay).await;
                }
                let screen = displays.prepare(options.clone()).await?;
                display_ms = preparation_started.elapsed().as_millis();
                B::warm_up([
                    screen.adapter,
                    screen.render_adapter.unwrap_or(screen.adapter),
                ]);
                let media_started = Instant::now();
                let media = lease
                    .capabilities(screen.clone(), encoding_settings.gpu_compatibility)
                    .await?;
                media_ms = media_started.elapsed().as_millis();
                anyhow::ensure!(
                    lease.requested(),
                    "{}",
                    crate::i18n::t().features.host_permission_expired
                );
                let prepared = Lease::<B>::negotiate(&options, screen, &media, encoding_settings)?;
                (
                    Some(prepared.screen),
                    prepared.config,
                    prepared.negotiated,
                    None,
                )
            };
            let peer_started = Instant::now();
            let peer = B::start(Start {
                screen,
                owner,
                cancel,
                displays: displays.clone(),
                servers,
                relay,
                config,
                stream: options.stream,
                negotiated,
                deferred,
                data_only,
                forwarding,
                camera_only,
            })
            .await?;
            tracing::info!(
                display_ms,
                media_ms,
                peer_ms = peer_started.elapsed().as_millis(),
                total_ms = preparation_started.elapsed().as_millis(),
                "host connection preparation completed"
            );
            Ok(peer)
        }
        .await;
        if result.is_err()
            && let Err(error) = displays.close().await
        {
            tracing::error!(%error,"initial display preparation rollback failed");
        }
        result
    })
}
