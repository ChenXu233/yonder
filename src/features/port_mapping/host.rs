//! Bind the shared port receiver to the participant's live permissions.
use crate::features::host::Lease;
use farwing_client_core::features::port_mapping::host;
pub(crate) use host::{Status, run};

pub(crate) type Receiver = host::Receiver<Lease>;

impl host::Access for Lease {
    fn requested(&self) -> bool {
        self.requested()
    }
    fn port_policy(&self) -> (bool, u64) {
        self.port_policy()
    }
    fn port_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.port_changes()
    }
    fn port_status(&self, status: Status) {
        self.port_status(status);
    }
    fn record_port(&self, target: String) {
        self.record_port(target);
    }
}
