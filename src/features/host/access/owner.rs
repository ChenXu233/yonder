//! Profile storage, forwarding settings to the resident and device enumeration.
use super::*;

impl Handle {
    pub(crate) fn load(account: &str, device: &str) -> Self {
        Self::load_store(
            account,
            device,
            false,
            settings::Store::new(account, device),
        )
    }
    pub(crate) fn load_guest(device: &str) -> Self {
        Self::load_store("guest", device, true, settings::Store::guest(device))
    }

    fn load_store(
        account: &str,
        device: &str,
        guest: bool,
        store: anyhow::Result<settings::Store>,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let scope = format!("{:x}", Sha256::digest(format!("{account}\0{device}")));
        let mut handle = Self::new(scope, guest);
        let result = store.and_then(|store| {
            handle.store = Some(store.clone());
            store.load()
        });
        handle.shared.restore(result);
        handle
    }

    pub(crate) fn wol_setup_action(
        &self,
        action: super::super::wol::setup::Action,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.is_guest() && self.active(),
            "{}",
            t().common.signed_out
        );
        use crate::platform::windows::host_service::resident;
        if resident::managed() {
            resident::call(resident::Request::WolSetup {
                account: self.account.clone(),
                action,
            })
            .map(|_| ())
        } else {
            self.wol_setup.act(action)
        }
    }

    pub(crate) fn wol_access(&self) -> super::super::wol::Access {
        self.shared.wol_access(&self.wol_setup)
    }

    pub(crate) async fn refresh_audio_devices(&self) {
        self.shared
            .refresh_audio_devices(|| {
                use crate::platform::windows::loopback;
                let devices = loopback::Devices::new()?;
                let endpoints = devices.list()?;
                let applications = loopback::applications::list(&endpoints)?;
                let devices = endpoints
                    .into_iter()
                    .map(|device| super::super::audio::Device {
                        name: device.name(),
                        id: device.id,
                    })
                    .collect();
                Ok((devices, applications))
            })
            .await;
    }

    pub(crate) async fn persist_settings(&self) {
        self.shared
            .persist_settings(|settings, assistance| async move {
                if crate::platform::windows::host_service::resident::managed() {
                    crate::platform::windows::host_service::resident::request(
                        crate::platform::windows::host_service::resident::Request::Settings {
                            account: self.account.clone(),
                            settings,
                            assistance,
                        },
                    )
                    .await
                    .map(|_| ())
                } else if let Some(store) = self.store.clone() {
                    tokio::task::spawn_blocking(move || store.save(settings, assistance))
                        .await
                        .map_err(|_| anyhow::anyhow!(t().features.host_settings_save_interrupted))
                        .and_then(|r| r)
                } else {
                    Err(anyhow::anyhow!(t().features.host_settings_unavailable))
                }
            })
            .await;
    }
}
