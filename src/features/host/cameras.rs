//! Native camera enumeration, controls and desktop notice.
use crate::media::camera::{Camera, Control, ControlState};
use crate::platform::camera;
use anyhow::Result;
pub(crate) use farwing_client_core::features::host::cameras::Use;
use farwing_client_core::features::host::cameras::{Backend, Devices};
use std::sync::{Arc, LazyLock};

pub(crate) static DEVICES: LazyLock<Arc<Devices>> = LazyLock::new(|| Devices::new(Windows));

#[cfg(feature = "desktop")]
pub(crate) fn read() -> Vec<Camera> {
    DEVICES.read()
}

struct Windows;
impl Backend for Windows {
    fn list(&self) -> Result<Vec<Camera>> {
        camera::list()
    }
    fn default_adapter(&self) -> Result<u64> {
        camera::default_adapter()
    }
    fn adjust(
        &self,
        id: &str,
        control: Control,
        value: i32,
        auto: bool,
    ) -> Result<Vec<ControlState>> {
        camera::set_control(id, control, value, auto)?;
        Ok(camera::controls(id).unwrap_or_default())
    }
    fn notice(&self, text: Option<String>) {
        if !cfg!(test) && crate::platform::windows::participant_overlay::capture_exclusion() {
            crate::platform::windows::camera_notice::set(
                text,
                crate::i18n::t().camera.stop,
                || DEVICES.stop_all(),
            );
        }
    }
}
