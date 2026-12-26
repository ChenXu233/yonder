//! Windows desktop audio devices and their session permissions.
#[cfg(test)]
mod tests;

use super::Lease;
use crate::media::audio::sender::Transmitter;
use crate::platform::windows::{loopback, process_loopback};
use anyhow::{Result, ensure};
pub(crate) use audio::{DefaultDevices, Device, Status};
#[cfg(feature = "desktop")]
pub(crate) use audio::{Inventory, Selection};
use farwing_client_core::features::host::audio::{self, AudioOwner};

pub(crate) type Audio = audio::Audio<Windows>;

pub(crate) struct Windows;

impl audio::Backend for Windows {
    type Transmitter = Transmitter;
    type Devices = loopback::Devices;
    type Endpoint = loopback::Endpoint;
    type Capture = loopback::Subscription;
    type Exclusion = loopback::Leave;
    const INCLUDE_ALL: Self::Exclusion = loopback::Leave::Nothing;

    fn sent(transmitter: &Self::Transmitter) -> u64 {
        transmitter
            .rtp
            .sent
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    fn devices() -> Result<Self::Devices> {
        loopback::Devices::new()
    }
    fn changes(devices: &Self::Devices, selected: Option<&str>) -> audio::Changes {
        let changes = devices.changes(selected);
        audio::Changes {
            refresh: changes.refresh,
            rebuild: changes.rebuild,
        }
    }
    fn endpoint(devices: &Self::Devices, selected: Option<&str>) -> Result<Option<Self::Endpoint>> {
        devices.endpoint(selected)
    }
    fn id(endpoint: &Self::Endpoint) -> &str {
        &endpoint.id
    }
    fn name(endpoint: &Self::Endpoint) -> String {
        endpoint.name()
    }
    fn exclusion(selection: &audio::Selection, exclude_calls: bool) -> Result<Self::Exclusion> {
        if let Some(name) = selection.excluded_app.as_deref() {
            ensure!(
                selection.device.is_none() && process_loopback::supported(),
                "{}",
                crate::i18n::t().system.audio_app_unavailable
            );
            if let Some(pid) = loopback::applications::target(name)? {
                return Ok(loopback::Leave::Process {
                    pid,
                    cancel_calls: exclude_calls,
                });
            }
        }
        if !exclude_calls {
            return Ok(loopback::Leave::Nothing);
        }
        if selection.device.is_none()
            && process_loopback::supported()
            && let Some(pid) = process_loopback::control_center()
        {
            return Ok(loopback::Leave::Process {
                pid,
                cancel_calls: false,
            });
        }
        Ok(loopback::Leave::Calls)
    }
    fn subscribe(
        endpoint: &Self::Endpoint,
        leave: Self::Exclusion,
        samples: audio::Samples,
    ) -> Result<Self::Capture> {
        loopback::subscribe(endpoint, leave, samples)
    }
    fn poll(capture: &mut Self::Capture) -> Result<bool> {
        capture.poll()?;
        Ok(capture.producing())
    }
}

impl AudioOwner for Lease {
    fn requested(&self) -> bool {
        self.shared().requested()
    }
    fn granted(&self) -> bool {
        self.shared().granted(farwing_protocol::caps::AUDIO)
    }
    fn audio_quality(&self) -> crate::media::audio::encoder::Quality {
        self.shared().audio_quality()
    }
    fn audio_selection_changes(&self) -> tokio::sync::watch::Receiver<audio::Selection> {
        self.shared().audio_selection_changes()
    }
    fn audio_status(&self, status: Status) {
        self.shared().audio_status(status);
    }
    fn exclude_calls(&self) -> bool {
        self.host().exclude_calls()
    }
}

/// The forwarder uplink's sound: the host's device and quality.
pub(crate) struct HostAudio(pub(crate) super::access::Handle);

impl AudioOwner for HostAudio {
    fn requested(&self) -> bool {
        self.0.requested()
    }
    fn granted(&self) -> bool {
        true
    }
    fn audio_quality(&self) -> crate::media::audio::encoder::Quality {
        self.0.audio_quality()
    }
    fn audio_selection_changes(&self) -> tokio::sync::watch::Receiver<audio::Selection> {
        self.0.audio_selection_changes()
    }
    fn audio_status(&self, _status: Status) {}
    fn exclude_calls(&self) -> bool {
        self.0.exclude_calls()
    }
}
