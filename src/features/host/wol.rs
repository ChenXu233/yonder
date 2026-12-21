//! Bind registration and relay to the local network and the signed-in host.
pub(crate) mod setup;
use crate::features::wol;
use crate::platform::network::Watcher;
use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_client_core::features::host::operations::wol::Backend;
pub(crate) use farwing_client_core::features::host::operations::wol::{Access, Handle, Status};
use farwing_client_core::features::wol::{Interface, Sent, Target};
use farwing_client_core::transport::NetworkChanges;
use std::sync::Arc;

impl Backend for HostClient {
    type Watcher = Watcher;

    fn watch(changes: Arc<NetworkChanges>) -> Result<Watcher> {
        Watcher::new(changes)
    }

    fn inventory() -> Result<Vec<Interface>> {
        crate::platform::wol::inventory()
    }

    async fn send(target: Target, valid: impl Fn() -> bool + Send + 'static) -> Result<Sent> {
        wol::send(target, valid).await
    }

    fn relay(&self) -> &Handle {
        &self.host.wol
    }

    fn access(&self) -> Access {
        self.host.wol_access()
    }

    fn wol_status(&self, revision: u64, status: Status) {
        self.host.wol_status(revision, status);
    }

    async fn wol_info(&self, info: farwing_protocol::api::WolInfoRequest) -> Result<bool> {
        self.identity.wol_info(info).await
    }
}
