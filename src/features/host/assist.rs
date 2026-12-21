//! Windows assistance uses the same record store as the direct listener.
use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_client_core::features::host::assist::Client;
pub(crate) use farwing_client_core::features::host::assist::{
    Action, Handle, Mode, Passwords, Rotation, Settings, Snapshot,
};
use farwing_protocol::api::{AssistDecision, AssistPakeReply};
use tokio_util::sync::CancellationToken;

pub(crate) fn handle() -> Handle {
    Handle::new(
        crate::transport::NETWORK.records.clone(),
        crate::platform::desktop_state::session_locked,
    )
}

impl Client for HostClient {
    fn assistance(&self) -> &Handle {
        &self.host.assistance
    }
    fn ended(&self) -> CancellationToken {
        self.identity.ended()
    }
    fn ready(&self) -> bool {
        self.host.requested() && self.host.status().ready
    }
    fn offline(&self) -> bool {
        self.offline()
    }
    fn take_visit_ended(&self) -> bool {
        self.host.take_visit_ended()
    }
    fn update_settings(&self, settings: Settings) -> Result<()> {
        self.host.set_assistance(settings)?;
        let host = self.host.clone();
        tokio::spawn(async move { host.persist_settings().await });
        Ok(())
    }
    async fn identity(&self) -> Result<String> {
        self.identity.host_assist_identity().await
    }
    async fn reply_pake(&self, id: &str, reply: AssistPakeReply) -> Result<()> {
        self.identity.host_assist_pake(id, reply).await
    }
    async fn reply_decision(&self, id: &str, decision: AssistDecision) -> Result<()> {
        self.identity.host_assist_decision(id, decision).await
    }
}
