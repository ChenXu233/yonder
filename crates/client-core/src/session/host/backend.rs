//! Device operations used by the host session driver.
use super::Incoming;
use crate::account::api::{ClientIdentity, DevicePolicy};
use crate::features::host::access::AccessRequest;
use anyhow::Result;
use farwing_protocol::realtime::{Candidate, SessionRelays};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

/// The host-wide permission lease is bound to a fresh set of grants for each arrival.
/// All copies of that bound lease must see subsequent changes, including during setup.
pub trait Access: Clone + Send + Sync + 'static {
    fn requested(&self) -> bool;
    fn update(&self, ready: bool, message: &str);
    fn fail(&self, message: String);

    fn for_assistance(&self) -> Self;
    fn assist_grants(&self) -> Vec<String>;
    fn camera_allowed(&self) -> bool;
    fn bind(&self, grants: Vec<String>, limit: Option<&[String]>) -> Self;
    fn files_allowed(&self) -> bool;
    fn ports_allowed(&self) -> bool;
    fn grants(&self) -> Vec<String>;
    fn set_grants(&self, grants: Vec<String>);
    fn granted(&self, capability: &str) -> bool;
}

/// Metadata for opening one admitted participant. Forwarding applies only to
/// server media sessions. Direct ICE ports are scoped by the driver.
pub struct Preparation<'a> {
    pub incoming: &'a Incoming,
    pub direct: bool,
    pub forwarding: Option<bool>,
    pub cancel: CancellationToken,
}

/// The application owns device policy, the local trust store and media resources.
pub trait Backend: Clone + Send + Sync + 'static {
    type Access: Access;
    type Peer: MediaPeer;
    type Layout: Send + 'static;

    fn subscribe(&self) -> watch::Receiver<Option<AccessRequest>>;
    fn lease(&self, request: &AccessRequest) -> Self::Access;
    fn requested(&self) -> bool;
    fn end_reason(&self) -> &'static str;
    fn disabled(&self, message: String);
    fn status_message(&self) -> String;
    fn media_error(&self) -> Option<String>;
    fn invalidate_media(&self) -> impl Future<Output = ()> + Send;
    fn room_closed(&self);

    fn is_active(&self) -> bool;
    fn offline(&self) -> bool;
    fn is_guest(&self) -> bool;
    fn client_identity(&self) -> Result<ClientIdentity>;
    fn take_admission(&self, device: &str) -> Option<Option<[u8; 32]>>;
    fn accepting_direct(&self) -> bool;
    fn trusted_grants(&self, device: &str, key: &str) -> Option<Vec<String>>;
    fn no_longer_trusted(&self, key: &str) -> bool;

    fn desired_policy(&self) -> DevicePolicy;
    fn published_policy(&self) -> DevicePolicy;
    fn publish(&self, policy: DevicePolicy) -> impl Future<Output = Result<()>> + Send;

    /// Reserve the participant synchronously, before the next admission can
    /// observe the limit. Only the returned future runs on the preparation task.
    fn prepare(
        &self,
        access: &Self::Access,
        request: Preparation<'_>,
        layout: &mut Option<Self::Layout>,
    ) -> Result<impl Future<Output = Result<Self::Peer>> + Send + 'static>;
}

/// One peer owns its participant registration until close completes.
pub trait MediaPeer: Send + Sync + 'static {
    type LocalCandidate: Send + 'static;

    fn take_candidates(&mut self) -> mpsc::UnboundedReceiver<Self::LocalCandidate>;
    fn local_candidate(
        &self,
        raw: Self::LocalCandidate,
    ) -> impl Future<Output = Option<Candidate>> + Send;
    fn answer(
        &self,
        sdp: String,
        restart: bool,
        network: u8,
    ) -> impl Future<Output = Result<String>> + Send;
    fn add_candidate(&self, candidate: Candidate) -> impl Future<Output = Result<()>> + Send;
    fn set_server_budget(&self, kbps: u32);
    fn renew_relays(&self, relays: SessionRelays);
    fn access_revoked(&self) -> bool;
    fn ended(&self) -> bool;
    fn close(self) -> impl Future<Output = ()> + Send;
}

/// Optional local operations, such as a pending shutdown request. Await
/// `disconnect` only once a confirmed operation needs to end all sessions.
pub trait LocalEvents<B: Backend>: Send {
    type Event: Send;
    fn next(&mut self) -> impl Future<Output = Self::Event> + Send;
    fn handle(
        &mut self,
        event: Self::Event,
        client: B,
        disconnect: impl Future<Output = ()> + Send,
    ) -> impl Future<Output = ()> + Send;
}

impl<B: Backend> LocalEvents<B> for () {
    type Event = std::convert::Infallible;
    async fn next(&mut self) -> Self::Event {
        std::future::pending().await
    }
    async fn handle(&mut self, event: Self::Event, _: B, _: impl Future<Output = ()> + Send) {
        match event {}
    }
}
