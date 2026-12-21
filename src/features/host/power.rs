//! The local user or the resident service performs an approved power action.
use crate::platform::windows::{host_service, system_power};
use crate::session::host_client::HostClient;
use anyhow::Result;
use farwing_client_core::features::host::operations::power::Backend;
pub(crate) use farwing_client_core::features::host::operations::power::Action;

impl Backend for HostClient {
    fn power_permitted(&self) -> bool {
        self.host.power_permitted()
    }

    fn probe() -> Result<()> {
        system_power::probe()
    }

    async fn power_response(&self, request_id: String, code: i32, message: String) -> Result<()> {
        self.identity.power_response(request_id, code, message).await
    }

    fn begin_power(&self) -> Result<()> {
        self.host.begin_power()
    }

    fn execute(&self, action: Action) -> Result<()> {
        if host_service::resident::is_owner() {
            host_service::requests::power(action)
        } else {
            system_power::execute(action)
        }
    }

    fn power_result(&self, result: Result<(), String>) {
        self.host.power_result(result);
    }
}
