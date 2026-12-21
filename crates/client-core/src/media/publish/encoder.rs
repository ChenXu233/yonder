//! Encoder admission, capability verification and fallback across native backends.
use crate::media::encoding::{Backend, Format};
use crate::media::video_format::VideoFormatSignature;

#[cfg(feature = "host")]
mod cache;
#[cfg(feature = "host")]
pub use cache::{Cache, Capabilities, Provider};
#[cfg(feature = "host")]
mod probe;
#[cfg(feature = "host")]
pub use probe::{Probe, probe};
#[cfg(feature = "host")]
mod stream;
#[cfg(feature = "host")]
pub use stream::{Prepared, Selection, config_of, configure, select, valid};

/// A format or driver rejected this candidate. Other encoders may still work.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SwitchCandidate(pub String);

/// PCI vendors of the hardware backends supported by this build.
pub fn hardware_backend(vendor: u32) -> Option<Backend> {
    match vendor {
        0x10de => Some(Backend::Nvidia),
        0x1002 => Some(Backend::Amd),
        0x8086 => Some(Backend::Intel),
        _ => None,
    }
}

/// A padded coded picture is valid when the requested visible picture matches.
pub fn matches_output(actual: &VideoFormatSignature, format: Format, size: (u32, u32)) -> bool {
    actual.chroma_format_idc == format.chroma
        && actual.bit_depth_luma == format.depth
        && actual.bit_depth_chroma == format.depth
        && (actual.visible_width, actual.visible_height) == size
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_validation_uses_the_visible_picture_and_both_bit_depths() {
        let mut output = VideoFormatSignature {
            coded_width: 1920,
            coded_height: 1088,
            visible_width: 1920,
            visible_height: 1080,
            crop_left: 0,
            crop_top: 0,
            chroma_format_idc: 1,
            bit_depth_luma: 8,
            bit_depth_chroma: 8,
        };
        let size = (1920, 1080);
        assert!(matches_output(&output, Format::AVC, size));
        assert!(!matches_output(&output, Format::AVC, (1920, 1088)));
        output.bit_depth_chroma = 10;
        assert!(!matches_output(&output, Format::AVC, size));
        output.bit_depth_chroma = 8;
        output.bit_depth_luma = 10;
        assert!(!matches_output(&output, Format::AVC, size));
        output.bit_depth_luma = 8;
        output.chroma_format_idc = 3;
        assert!(!matches_output(&output, Format::AVC, size));
    }
}
