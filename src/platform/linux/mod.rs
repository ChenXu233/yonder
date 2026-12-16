pub(crate) mod credentials;
pub(crate) mod device_profile;
pub(crate) mod network;

pub(crate) mod display {
    use crate::media::LocalDisplayInfo;
    pub fn detect_local_display() -> anyhow::Result<LocalDisplayInfo> {
        let (connection, index) = x11rb::connect(None)?;
        use x11rb::connection::Connection;
        let screen = &connection.setup().roots[index];
        Ok(LocalDisplayInfo {
            width: screen.width_in_pixels.into(),
            height: screen.height_in_pixels.into(),
            ..LocalDisplayInfo::FALLBACK
        })
    }
}

pub(crate) mod display_hdr {
    // All Linux presenter surfaces are converted to 8-bit SDR RGBA.
    pub(crate) const fn any_hdr() -> bool {
        false
    }
}
