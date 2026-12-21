//! The Windows file executor may run in an ordinary-user service child.
use super::Lease;
use crate::features::file_transfer::host::{agent::Backend, notices};
use anyhow::Result;
use farwing_client_core::features::file_transfer::host;
pub(crate) use host::Status;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

impl host::Access for Lease {
    type Executor = Backend;

    fn requested(&self) -> bool {
        self.shared().requested()
    }
    fn file_access(&self) -> bool {
        self.shared().file_access()
    }
    fn file_status(&self, status: Status) {
        self.shared().file_status(status);
    }
    fn file_notices(&self, updates: Vec<notices::Notice>) {
        self.shared().file_notices(updates);
    }
}

impl host::Executor for Backend {
    fn open(scope: String, stop: CancellationToken) -> Result<Self> {
        Backend::new(scope, stop)
    }
    fn policy(&self, enabled: bool, capabilities: host::Capabilities) -> u64 {
        Backend::policy(self, enabled, capabilities)
    }
    fn input(&self) -> mpsc::Sender<(u64, Vec<u8>)> {
        self.input.clone()
    }
    fn notify(&self) {
        Backend::notify(self);
    }
    fn output(&mut self) -> &mut mpsc::Receiver<(u64, host::Packet)> {
        &mut self.output
    }
    fn notices(&self) -> Vec<notices::Notice> {
        self.notices.take()
    }
    fn status(&self, enabled: bool) -> Status {
        Status {
            active: enabled && self.ready.load(Ordering::Acquire),
            error: super::lock(&self.error).clone(),
        }
    }
    async fn close(self) -> Vec<notices::Notice> {
        Backend::close(self).await
    }
}
