//! Direct connections, network settings, discovery and application-level flow control.
pub mod direct;
pub mod nat;
pub mod outbox;
pub mod transfer;

use std::sync::atomic::{AtomicU64, Ordering};

/// One watcher per consumer. The revision invalidates work queued on an old route
/// even when several native notifications coalesce into a single wake-up.
#[derive(Default)]
pub struct NetworkChanges {
    revision: AtomicU64,
    pub notify: tokio::sync::Notify,
}

impl NetworkChanges {
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn changed(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.notify.notify_one();
    }
}
