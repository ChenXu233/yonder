//! Create touch and pen devices on demand on the input thread.
use crate::platform::windows::input::pointer::Device;
use anyhow::Result;
use farwing_client_core::features::host::input::pointers::{Inject, PenPoint, TouchPoint};

/// The synthetic touch and pen devices, created when first used.
#[derive(Default)]
pub(super) struct Devices {
    touch: Option<Device>,
    pen: Option<Device>,
}

impl Inject for Devices {
    fn touch(&mut self, frame: &[TouchPoint]) -> Result<()> {
        if self.touch.is_none() {
            self.touch = Some(Device::touch()?);
            tracing::info!("host synthetic touch device created");
        }
        self.touch
            .as_ref()
            .expect("created above")
            .touch_frame(frame)
    }
    fn pen(&mut self, point: &PenPoint) -> Result<()> {
        if self.pen.is_none() {
            self.pen = Some(Device::pen()?);
            tracing::info!("host synthetic pen device created");
        }
        self.pen.as_ref().expect("created above").pen_frame(point)
    }
    fn close(&mut self) {
        self.touch = None;
        self.pen = None;
    }
}
