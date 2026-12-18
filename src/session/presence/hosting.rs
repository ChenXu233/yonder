//! Incoming requests and local participants belong to the hosting process.
use super::{PresenceEvent, PresenceState};
use crate::account::{api::RealtimeTicket, client::AuthenticatedClient};
use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_client_core::session::{
    presence::{self, Participants},
    signal::{SignalSession, router::Router},
};
use farwing_protocol::realtime::{Envelope, types};
use std::sync::{Arc, mpsc::Sender};
use tokio_util::sync::CancellationToken;

pub(super) async fn run(
    client: &HostClient,
    events: Sender<PresenceEvent>,
    task_cancel: CancellationToken,
) -> Result<()> {
    // This process hosts: its participants' records go up with its account.
    if let Some(account) = client.account() {
        let cancel = task_cancel.clone();
        tokio::spawn(async move { crate::account::records::upload(&account, &cancel).await });
    }
    let _assistance = crate::features::host::assist::Running::start(client.clone());
    let offline = client.offline();
    let _wol = (!offline).then(|| crate::features::host::wol::Running::start(client.clone()));
    let _wol_setup =
        (!offline).then(|| crate::features::host::wol::setup::Running::start(client.clone()));
    // One host session serves server and direct participants
    // (`docs/protocol/v2-design.md` §12). It outlives each server connection,
    // and runs on its own while the server is unreachable or not used.
    let router = Router::new();
    let direct =
        crate::transport::direct::host::Supervisor::start(client.clone(), Arc::clone(&router));
    let mut host = LocalHost {
        session: crate::session::host::Session::new(client.clone()),
        local: SignalSession::offline(Arc::clone(&router)),
        router,
    };
    let result = if offline {
        let _ = events.send(PresenceEvent::State(PresenceState::Offline));
        host.session
            .run(&mut host.local, task_cancel.cancelled())
            .await
    } else {
        let direct_enabled = crate::transport::nat::settings::current().direct;
        crate::transport::signal::PROFILE
            .serve(client, &mut host, direct_enabled, &events, &task_cancel)
            .await
    };
    tracing::info!("host presence closing: host session");
    host.session.close().await;
    tracing::info!("host presence closing: local signalling");
    let _ = host.local.close().await;
    tracing::info!("host presence closing: direct endpoint");
    drop(direct);
    tracing::info!("host presence closed");
    result
}

struct LocalHost {
    session: crate::session::host::Session,
    local: SignalSession,
    router: Arc<Router>,
}

impl Participants for LocalHost {
    async fn while_connecting<F: Future<Output: Send> + Send>(
        &mut self,
        until: F,
    ) -> Result<F::Output> {
        self.session.run(&mut self.local, until).await
    }

    fn attach(&mut self, signal: &mut SignalSession) {
        signal.attach_router(Arc::clone(&self.router));
        self.session.server_connected();
    }

    async fn run(
        &mut self,
        signal: &mut SignalSession,
        watch: impl Future<Output = ()> + Send,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let result = self.session.run(signal, watch).await;
        if !cancel.is_cancelled() {
            self.session.retain_direct(&mut self.local).await;
        }
        result
    }
}

impl presence::Endpoint for HostClient {
    type Client = AuthenticatedClient;

    fn account_client(&self) -> Option<Arc<AuthenticatedClient>> {
        HostClient::account(self)
    }

    fn ended(&self) -> CancellationToken {
        HostClient::ended(self)
    }

    async fn ticket(&self) -> Result<RealtimeTicket> {
        self.presence_ticket().await
    }

    async fn wait_requested(&self) -> Result<()> {
        if self.is_guest() {
            let mut desired = self.host.subscribe();
            while !self.host.requested() {
                desired.changed().await?;
            }
        }
        Ok(())
    }

    fn online(&self, online: bool) {
        self.host.wol.online(online);
    }

    fn host_push(&self, push: &Envelope, cancel: &CancellationToken) -> bool {
        if self.host.assistance.push(push) || self.is_guest() {
            return true;
        }
        if push.kind == types::WOL_WAKE {
            if self.host.wol_permitted() {
                self.host.wol.push(push, cancel);
            }
            return true;
        }
        self.host.power.push(push)
    }

    /// Keep host access decisions available to direct participants while offline.
    fn refresh_access(&self) {
        let client = self.clone();
        tokio::spawn(async move {
            if let Err(error) = client.refresh_account_cache().await {
                tracing::debug!(error = %format!("{error:#}"), "account device cache not refreshed");
            }
        });
    }
}
