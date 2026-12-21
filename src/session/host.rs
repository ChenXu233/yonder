//! Windows host resources for the shared session driver.
use super::host_client::HostClient;
use crate::account::api::{ClientIdentity, DevicePolicy};
use crate::features::host::{self, AccessRequest, Lease, desktop, peer::Peer, power};
use crate::i18n::t;
use crate::transport::direct::store;
use anyhow::{Context, Result};
use farwing_client_core::session::host::{Access, Backend, LocalEvents, MediaPeer, Preparation};
use farwing_net::rtc::{
    controller::rtc_ice_servers,
    negotiation::{from_candidate_init, to_candidate_init},
};
use farwing_protocol::realtime::{Candidate, SessionRelays};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;

impl Backend for HostClient {
    type Access = Lease;
    type Peer = Peer;
    type Layout = Arc<host::displays::Session>;

    fn subscribe(&self) -> watch::Receiver<Option<AccessRequest>> {
        self.host.subscribe()
    }
    fn lease(&self, request: &AccessRequest) -> Lease {
        self.host.lease(request)
    }
    fn requested(&self) -> bool {
        self.host.requested()
    }
    fn end_reason(&self) -> &'static str {
        self.host.end_reason()
    }
    fn disabled(&self, message: String) {
        self.host.update(false, false, message);
    }
    fn status_message(&self) -> String {
        self.host.status().message
    }
    fn media_error(&self) -> Option<String> {
        self.host.status().error
    }
    async fn invalidate_media(&self) {
        self.host.invalidate_media().await
    }
    fn room_closed(&self) {
        self.host.room_closed();
    }

    fn is_active(&self) -> bool {
        HostClient::is_active(self)
    }
    fn offline(&self) -> bool {
        HostClient::offline(self)
    }
    fn is_guest(&self) -> bool {
        HostClient::is_guest(self)
    }
    fn client_identity(&self) -> Result<ClientIdentity> {
        HostClient::client_identity(self)
    }
    fn take_admission(&self, device: &str) -> Option<Option<[u8; 32]>> {
        self.host.assistance.take_admission(device)
    }
    fn accepting_direct(&self) -> bool {
        crate::transport::direct::host::accepting()
    }
    fn trusted_grants(&self, id: &str, key: &str) -> Option<Vec<String>> {
        let device = store::find_trusted(key).filter(|d| d.device_id == id)?;
        store::touch_trusted(&device.public_key);
        Some(store::with_view(&device.grants))
    }
    fn no_longer_trusted(&self, key: &str) -> bool {
        store::no_longer_trusted(key)
    }

    fn desired_policy(&self) -> DevicePolicy {
        HostClient::desired_policy(self)
    }
    fn published_policy(&self) -> DevicePolicy {
        HostClient::published_policy(self)
    }
    async fn publish(&self, policy: DevicePolicy) -> Result<()> {
        HostClient::publish(self, policy).await
    }

    fn prepare(
        &self,
        authorization: &Lease,
        request: Preparation<'_>,
        layout: &mut Option<Self::Layout>,
    ) -> Result<impl Future<Output = Result<Peer>> + Send + 'static> {
        let incoming = request.incoming;
        let encoding_settings = self.host.encoding_settings();
        let session_id = incoming.attempt.session_id();
        let servers = rtc_ice_servers(&incoming.ice_servers);
        let owner = authorization.peer_lease()?;
        owner.controller(
            &incoming.options.device_id,
            &incoming.attempt.participant_id,
            &incoming.controller.public_key,
        );
        owner.bind_session(session_id);
        owner.set_record(
            &incoming.visit,
            &incoming.controller.device_id,
            request
                .direct
                .then(|| incoming.direct_record(chrono::Utc::now().timestamp())),
        );
        owner.set_profile(&incoming.profile());
        let options = incoming.options.clone();
        let data_only = options.data_only();
        let camera_only = incoming.attempt.camera_only();
        let prepare_desktop = incoming.attempt.prepare_desktop();
        let cancel = request.cancel;
        let lease = owner.with_cancellation(cancel.clone());
        // The display layout is shared: the first participant creates it
        // (under the host-wide lease, so it outlives that participant).
        let displays = match layout
            .as_ref()
            .and_then(|d| d.is_open().then(|| d.attach()).flatten())
        {
            Some(displays) => displays,
            None => {
                let displays =
                    host::displays::Session::new(authorization.clone(), &options.device_id)?;
                *layout = Some(displays.clone());
                displays
            }
        };
        let relay = incoming.attempt.force_relay;
        let forwarding_session = request
            .forwarding
            .map(|allowed| host::forwarding::Subscription {
                client: self.clone(),
                session_id: session_id.to_owned(),
                allowed,
                e2ee_only: options.e2ee_only,
            });
        Ok(async move {
            let preparation_started = std::time::Instant::now();
            let result = async {
                let mut display_ms = 0;
                let mut media_ms = 0;
                let (screen, config, negotiated, deferred) = if !prepare_desktop {
                    (
                        None,
                        crate::media::publish::VideoConfig {
                            capturing: false,
                            sending: false,
                            ..Default::default()
                        },
                        Arc::new(crate::media::publish::format::Negotiated::deferred()),
                        Some(host::peer::screens::Deferred {
                            options: options.for_desktop(),
                            encoding: encoding_settings,
                        }),
                    )
                } else {
                    // Measurement aid: a slow preparation (an encoder check
                    // after a display change takes 10–15 s).
                    if let Some(ms) = std::env::var("FARWING_DEV_HOST_PREPARE_MS")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(ms.min(60_000))).await;
                    }
                    let screen = displays.prepare(options.clone()).await?;
                    display_ms = preparation_started.elapsed().as_millis();
                    // Load the GPU driver while the peer connection is prepared.
                    crate::platform::capture::warm_up(&[
                        screen.adapter,
                        screen.render_adapter.unwrap_or(screen.adapter),
                    ]);
                    let media_started = std::time::Instant::now();
                    let media = lease
                        .prepare_media(screen.clone(), encoding_settings.gpu_compatibility)
                        .await?;
                    media_ms = media_started.elapsed().as_millis();
                    anyhow::ensure!(lease.requested(), "本次被控许可已失效");
                    let capabilities = encoding_settings
                        .select(&media.codecs, crate::media::publish::backend_filter())?;
                    let prepared =
                        desktop::Prepared::new(&options, screen, &capabilities, encoding_settings)?;
                    (
                        Some(prepared.screen),
                        prepared.config,
                        prepared.negotiated,
                        None,
                    )
                };
                let peer_started = std::time::Instant::now();
                let peer = Peer::new(
                    screen,
                    owner,
                    cancel,
                    displays.clone(),
                    servers,
                    relay,
                    config,
                    options.stream,
                    negotiated,
                    deferred,
                    data_only,
                    forwarding_session,
                    camera_only,
                )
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
                tracing::error!(%error, "initial display preparation rollback failed");
            }
            result
        })
    }
}

impl Access for Lease {
    fn requested(&self) -> bool {
        Lease::requested(self)
    }
    fn update(&self, ready: bool, message: &str) {
        Lease::update(self, ready, false, message);
    }
    fn fail(&self, message: String) {
        Lease::fail(self, message);
    }
    fn for_assistance(&self) -> Self {
        Lease::for_assistance(self)
    }
    fn assist_grants(&self) -> Vec<String> {
        Lease::assist_grants(self)
    }
    fn camera_allowed(&self) -> bool {
        self.host().camera_settings().allowed
    }
    fn bind(&self, grants: Vec<String>, limit: Option<&[String]>) -> Self {
        self.with_grants(grants).with_limit(limit)
    }
    fn files_allowed(&self) -> bool {
        self.file_access()
    }
    fn ports_allowed(&self) -> bool {
        self.port_policy().0
    }
    fn grants(&self) -> Vec<String> {
        Lease::grants(self)
    }
    fn set_grants(&self, grants: Vec<String>) {
        Lease::set_grants(self, grants)
    }
    fn granted(&self, capability: &str) -> bool {
        Lease::granted(self, capability)
    }
}

impl MediaPeer for Peer {
    type LocalCandidate = RTCIceCandidateInit;
    fn take_candidates(&mut self) -> mpsc::UnboundedReceiver<RTCIceCandidateInit> {
        std::mem::replace(&mut self.candidates, mpsc::unbounded_channel().1)
    }

    async fn local_candidate(&self, raw: RTCIceCandidateInit) -> Option<Candidate> {
        let candidate = Peer::local_candidate(self, raw).await?;
        Some(from_candidate_init(&candidate))
    }
    async fn answer(&self, sdp: String, restart: bool, network: u8) -> Result<String> {
        Peer::answer(self, sdp, restart, network).await
    }
    async fn add_candidate(&self, candidate: Candidate) -> Result<()> {
        Peer::add_candidate(self, to_candidate_init(candidate)).await
    }
    fn set_server_budget(&self, kbps: u32) {
        Peer::set_server_budget(self, kbps)
    }
    fn renew_relays(&self, relays: SessionRelays) {
        if let (Some(forward), Some(key)) = (relays.forward, self.participant()) {
            host::forwarding::set_allowed(key, forward);
        }
        self.renew_ice_servers(rtc_ice_servers(&relays.ice_servers));
    }
    fn access_revoked(&self) -> bool {
        Peer::access_revoked(self)
    }
    fn ended(&self) -> bool {
        Peer::ended(self)
    }
    async fn close(self) {
        Peer::close(self).await
    }
}

impl LocalEvents<HostClient> for power::Inbox {
    type Event = power::Event;
    async fn next(&mut self) -> power::Event {
        power::Inbox::next(self).await
    }
    async fn handle(
        &mut self,
        event: power::Event,
        client: HostClient,
        disconnect: impl Future<Output = ()> + Send,
    ) {
        match event {
            power::Event::Prepare(request) => {
                self.prepare(request, client);
            }
            power::Event::Ready(result) => {
                let operation = async {
                    let request = result?;
                    anyhow::ensure!(
                        request.valid() && client.is_active(),
                        "{}",
                        t().features.power_request_cancelled
                    );
                    client.host.begin_power()?;
                    // Tell every participant first, so its viewer waits for the
                    // host to come back instead of reporting a closed session.
                    use crate::protocol::host_event::kind;
                    let event = match request.action() {
                        power::Action::Reboot => kind::RESTARTING,
                        power::Action::Shutdown => kind::SHUTTING_DOWN,
                    };
                    host::participants::broadcast_host_event(event);
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    disconnect.await;
                    // Keep the presence access lease: Windows may cancel shutdown for
                    // unsaved applications, and the owner must still be reconnectable.
                    let client = client.clone();
                    let action = request.action();
                    let (completed, result) = tokio::sync::oneshot::channel();
                    // Thread-scoped privileges cannot leak into a reused runtime worker.
                    std::thread::Builder::new()
                        .name("host-power".into())
                        .spawn(move || {
                            let _ = completed.send(request.execute(&client));
                        })
                        .context(t().session.power_start_failed)?;
                    result.await.context(t().session.power_interrupted)??;
                    tracing::info!(?action, "Windows accepted remote power request");
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                if let Err(error) = &operation {
                    tracing::warn!(%error,"host power request was not completed");
                }
                client
                    .host
                    .power_result(operation.map_err(|e| e.to_string()));
            }
        }
    }
}
