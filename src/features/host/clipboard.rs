//! Bind shared clipboard and drag policies to the ordinary user agent.
pub(crate) mod agent;
mod frame;

use super::Lease;
use farwing_client_core::features::host::clipboard::Access;
pub(crate) use farwing_client_core::features::host::clipboard::{Settings, Status};

impl Access for Lease {
    type Backend = agent::Backend;

    fn requested(&self) -> bool {
        self.shared().requested()
    }
    fn clipboard_settings(&self) -> Settings {
        self.shared().clipboard_settings()
    }
    fn clipboard_pull(&self) -> Settings {
        self.shared().clipboard_pull()
    }
    fn file_access(&self) -> bool {
        self.shared().file_access()
    }
    fn clipboard_status(&self, status: Status) {
        self.shared().clipboard_status(status);
    }
}
