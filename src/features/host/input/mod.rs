//! One input registry per Windows host, shared by local and service execution.
use super::Lease;
use farwing_client_core::features::host::input::{Access, MAX_BATCH, Registry, wire};
pub(crate) use farwing_client_core::features::host::input::Geometry;
use std::sync::{Arc, LazyLock};

mod backend;
pub(crate) mod broker;
mod engine;
mod pointers;

pub(super) static REGISTRY: LazyLock<Arc<Registry>> =
    LazyLock::new(Registry::new::<backend::Backend>);

impl Access for Lease {
    fn requested(&self) -> bool {
        self.shared().requested()
    }
    fn granted(&self, capability: &str) -> bool {
        self.shared().granted(capability)
    }
    fn participant(&self) -> Option<u64> {
        self.shared().participant()
    }
    fn input_status(&self, backend: Option<&str>, error: Option<String>) {
        self.shared().input_status(backend, error)
    }
    fn record_control(&self) {
        self.shared().record_control()
    }
}
