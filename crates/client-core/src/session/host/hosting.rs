//! Run the host's online and direct sessions against the same participant room.
use super::{Backend as Host, Session};
use crate::account::{api::RealtimeTicket, client::AccountClient, records};
use crate::features::host::{
    assist,
    operations::{self, power, wol},
};
use crate::session::{
    presence::{self, PresenceEvent, PresenceState, Profile},
    signal::router::Router,
};
use crate::transport::direct::host as direct;
use anyhow::Result;
use farwing_protocol::realtime::{Envelope, types};
use std::sync::{Arc, mpsc::Sender};
use tokio_util::sync::CancellationToken;

/// Applications with a subset of these services can drive `Session` directly.
pub trait Backend:
    Host + assist::Client + power::Backend + wol::setup::Backend + direct::Client
{
    type Account: AccountClient;
    fn account(&self) -> Option<Arc<Self::Account>>;
    fn ticket(&self) -> impl Future<Output = Result<RealtimeTicket>> + Send;
    fn start_direct(&self, router: Arc<Router>) -> direct::Supervisor;
    fn direct_enabled(&self) -> bool;
    fn power(&self) -> &power::Handle;
}

#[derive(Clone)]
struct Endpoint<B>(B);

pub async fn run<B: Backend>(
    client: &B,
    profile: Profile,
    events: Sender<PresenceEvent>,
    task_cancel: CancellationToken,
) -> Result<()> {
    // This process hosts: its participants' records go up with its account.
    if let Some(account) = client.account() {
        let cancel = task_cancel.clone();
        tokio::spawn(async move { records::upload(account.account(), &cancel).await });
    }
    let _assistance = assist::Running::start(client.clone());
    let offline = Host::offline(client);
    let _wol = (!offline).then(|| wol::Running::start(client.clone()));
    let _wol_setup = (!offline).then(|| wol::setup::Running::start(client.clone()));
    // One host session serves server and direct participants
    // (`docs/protocol/v2-design.md` §12). It outlives each server connection,
    // and runs on its own while the server is unreachable or not used.
    let router = Router::new();
    let direct = client.start_direct(Arc::clone(&router));
    let mut host = Session::new(client.clone(), router, client.power().bind());
    let result = if offline {
        let _ = events.send(PresenceEvent::State(PresenceState::Offline));
        host.serve_offline(&task_cancel).await
    } else {
        let endpoint = Endpoint(client.clone());
        profile
            .serve(
                &endpoint,
                &mut host,
                client.direct_enabled(),
                &events,
                &task_cancel,
            )
            .await
    };
    tracing::info!("host presence closing: host session");
    host.close().await;
    tracing::info!("host presence closing: direct endpoint");
    drop(direct);
    tracing::info!("host presence closed");
    result
}

impl<B: Backend> presence::Endpoint for Endpoint<B> {
    type Client = B::Account;

    fn account_client(&self) -> Option<Arc<B::Account>> {
        self.0.account()
    }

    fn ended(&self) -> CancellationToken {
        operations::Account::ended(&self.0)
    }

    async fn ticket(&self) -> Result<RealtimeTicket> {
        self.0.ticket().await
    }

    async fn wait_requested(&self) -> Result<()> {
        if Host::is_guest(&self.0) {
            let mut desired = self.0.subscribe();
            while !Host::requested(&self.0) {
                desired.changed().await?;
            }
        }
        Ok(())
    }

    fn online(&self, online: bool) {
        self.0.relay().online(online);
    }

    fn host_push(&self, push: &Envelope, cancel: &CancellationToken) -> bool {
        if assist::Client::assistance(&self.0).push(push) || Host::is_guest(&self.0) {
            return true;
        }
        if push.kind == types::WOL_WAKE {
            if self.0.access().relay_permitted() {
                self.0.relay().push(push, cancel);
            }
            return true;
        }
        self.0.power().push(push)
    }

    /// Keep host access decisions available to direct participants while offline.
    fn refresh_access(&self) {
        let client = self.0.clone();
        tokio::spawn(async move {
            if let Err(error) = client.refresh_account_cache().await {
                tracing::debug!(error = %format!("{error:#}"), "account device cache not refreshed");
            }
        });
    }
}
