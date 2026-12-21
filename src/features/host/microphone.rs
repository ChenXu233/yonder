//! Windows virtual microphone and its default-device routing.
mod routing;
#[cfg(test)]
mod tests;

use super::{Lease, audio::DefaultDevices};
use crate::media::audio::mix;
use crate::platform::windows::virtual_audio;
use anyhow::Result;
use farwing_client_core::features::host::microphone as shared;
pub(crate) use shared::Status;
use std::sync::{Arc, LazyLock, atomic::AtomicBool};
use tokio_util::sync::CancellationToken;

static MIXER: LazyLock<shared::Registry> = LazyLock::new(Default::default);

pub(crate) fn start(
    lease: Lease,
    cancel: CancellationToken,
    connected: Arc<AtomicBool>,
) -> Result<shared::Session> {
    shared::Session::new::<Windows>(&MIXER, lease, cancel, connected)
}

impl shared::Access for Lease {
    fn requested(&self) -> bool {
        self.shared().requested()
    }
    fn microphone_granted(&self) -> bool {
        self.shared().granted(farwing_protocol::caps::MICROPHONE)
    }
    fn audio_defaults(&self) -> DefaultDevices {
        self.shared().audio_defaults()
    }
    fn microphone_status(&self, status: Status) {
        self.shared().microphone_status(status);
    }
}

struct Windows;
impl shared::Backend for Windows {
    type Decoder = mix::Decoder;
    type Bridge = Bridge;
    type Routing = routing::Defaults;
    type Priority = virtual_audio::AudioPriority;

    fn priority() -> Result<Self::Priority> {
        virtual_audio::AudioPriority::enter()
    }
}

fn bridge_error(error: anyhow::Error) -> anyhow::Error {
    use windows::Win32::Foundation::{
        ERROR_DEV_NOT_EXIST, ERROR_DEVICE_NOT_CONNECTED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    };
    let unavailable = error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|e| {
            [
                ERROR_FILE_NOT_FOUND,
                ERROR_PATH_NOT_FOUND,
                ERROR_DEV_NOT_EXIST,
                ERROR_DEVICE_NOT_CONNECTED,
            ]
            .iter()
            .any(|code| e.code() == code.to_hresult())
        });
    if unavailable {
        shared::component_unavailable(error)
    } else {
        error
    }
}

// The driver expects its full snapshot, including the original sequence and ABI.
struct Bridge {
    device: virtual_audio::Bridge,
    state: virtual_audio::State,
}

impl Bridge {
    fn snapshot(&self) -> shared::State {
        shared::State {
            generation: self.state.generation,
            microphone_running: self.state.microphone_running != 0,
            speaker_running: self.state.speaker_running != 0,
            microphone_frames: self.state.microphone_frames,
            microphone_underrun: self.state.microphone_underrun,
        }
    }
}

impl shared::Bridge for Bridge {
    fn open() -> Result<Self> {
        Ok(Self {
            device: virtual_audio::Bridge::open().map_err(bridge_error)?,
            state: Default::default(),
        })
    }
    fn enable(&mut self, enabled: bool) -> Result<shared::State> {
        self.state = self.device.enable(false, enabled)?;
        Ok(self.snapshot())
    }
    fn state(&mut self) -> Result<shared::State> {
        self.state = self.device.state()?;
        Ok(self.snapshot())
    }
    fn write(&mut self, samples: &[f32]) -> Result<()> {
        self.device.write(&self.state, samples)
    }
    fn wait(&mut self, timeout_ms: u32) -> Result<()> {
        self.device.wait(&self.state, timeout_ms).map(|_| ())
    }
}
