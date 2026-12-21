//! Hardware-specific operations for the shared Wake-on-LAN setup flow.
use crate::i18n::t;
use crate::platform::windows::{components, host_service, wol as network};
use crate::session::host_client::HostClient;
use anyhow::{Context, Result};
use farwing_client_core::features::host::operations::wol::setup;
pub(crate) use network::setup::AdapterKey;
use network::setup::{Adapter, Property};
use tokio_util::sync::CancellationToken;

pub(crate) type Action = setup::Action<AdapterKey>;
pub(crate) type Handle = setup::Handle<AdapterKey>;
pub(crate) type Status = setup::Status<AdapterKey, Property>;

impl setup::Key for AdapterKey {
    fn validate(&self) -> Result<()> {
        AdapterKey::validate(self)
    }

    fn mac(&self) -> &str {
        &self.mac
    }
}

impl setup::Backend for HostClient {
    type Key = AdapterKey;
    type Property = Property;

    fn setup(&self) -> &Handle {
        &self.host.wol_setup
    }

    fn wol_setup_status(&self, status: Status) {
        self.host.wol_setup_status(status);
    }

    async fn wol_enabled(&self) -> Result<bool> {
        self.identity.wol_enabled().await
    }

    async fn set_wol_enabled(&self, enabled: bool) -> Result<()> {
        self.identity.set_wol_enabled(enabled).await
    }

    async fn hardware(
        key: Option<AdapterKey>,
        configure: bool,
        token: CancellationToken,
    ) -> Result<Vec<Adapter>> {
        tokio::task::spawn_blocking(move || {
            if configure {
                network::setup::configure(
                    key.as_ref().context(t().features.wol_no_adapter_selected)?,
                    &token,
                )
            } else {
                network::setup::inspect(key.as_ref(), false, &token)
            }
        })
        .await
        .context(t().features.wol_adapter_setup_interrupted)?
    }

    fn unattended() -> bool {
        components::status(components::Kind::HostService).is_ok_and(|s| s.ready)
    }

    fn ensure_startup() -> Result<()> {
        if !host_service::resident::is_owner() {
            host_service::startup::set_image(true, &std::env::current_exe()?)
                .context(t().features.wol_startup_failed)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resident_setup_messages_keep_the_native_adapter_schema() -> Result<()> {
        let key = json!({
            "guid":"00112233-4455-6677-8899-aabbccddeeff",
            "mac":"02000000000A"
        });
        let request = json!({"Enable": {"adapter": key, "confirmed": true}});
        let action: Action = serde_json::from_value(request.clone())?;
        assert_eq!(serde_json::to_value(&action)?, request);
        let Action::Enable { adapter, .. } = action else {
            unreachable!()
        };
        adapter.validate()?;
        let snapshot = json!({
            "busy":false, "checked":true, "enabled":true, "default_index":7,
            "unattended":true, "message":"ok", "error":null,
            "adapters":[{
                "key":key, "name":"LAN", "description":"test", "index":7,
                "connected":true, "items":[{"key":"DeviceWake","value":"1","writable":true}],
                "errors":[]
            }]
        });
        let status: Status = serde_json::from_value(snapshot.clone())?;
        assert_eq!(status.adapters[0].key, adapter);
        assert_eq!(serde_json::to_value(status)?, snapshot);
        Ok(())
    }
}
