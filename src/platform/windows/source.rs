//! Where an encoder pipeline's frames come from (`docs/protocol/camera-design.md`
//! §9.1): the pipeline, the encoder probe and the encode groups see only this,
//! not the desktop capture behind it.
use super::capture::{Desktop, Frame, Source};
pub(crate) use super::cursor_shape::Snapshot;
#[cfg(feature = "host")]
pub(crate) use super::host_service::activity::Work;
use anyhow::Result;
pub(crate) use windows::Win32::Graphics::Direct3D11::ID3D11Device as Device;

pub(crate) fn device_lost(device: &Device) -> bool {
    unsafe { device.GetDeviceRemovedReason() }.is_err()
}

pub(crate) type FrameSource =
    dyn crate::media::capture::FrameSource<Device = Device, Frame = Frame>;

/// Open `source` for an encoder pipeline.
pub(crate) fn open(source: &Source) -> Result<Box<FrameSource>> {
    match source {
        Source::Screen(screen) => Ok(Box::new(Desktop::open_selected(screen)?)),
        Source::Camera(camera) => Ok(Box::new(super::camera::Capture::open(camera)?)),
    }
}

impl crate::media::capture::FrameSource for Desktop {
    type Device = Device;
    type Frame = Frame;
    fn device(&self) -> &Device {
        &self.device
    }
    fn generation(&self) -> u64 {
        self.generation
    }
    fn available(&self) -> bool {
        self.available
    }
    fn hdr_available(&self) -> bool {
        Desktop::hdr_available(self)
    }
    fn backend_name(&self) -> &'static str {
        Desktop::backend_name(self)
    }
    fn descriptor(&self) -> Source {
        Source::Screen(self.screen.clone())
    }
    fn waits_for_present(&self) -> bool {
        Desktop::waits_for_present(self)
    }
    fn cursor(&self) -> Option<Snapshot> {
        self.cursor.clone()
    }
    fn next(
        &mut self,
        timeout: u32,
        tier: crate::media::geometry::Tier,
        cursor: bool,
        hdr: bool,
        maximum: (u32, u32),
    ) -> Result<Option<Frame>> {
        Desktop::next(self, timeout, tier, cursor, hdr, maximum)
    }
}
