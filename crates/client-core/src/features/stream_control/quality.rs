//! The stream-quality tiers a controller offers.
use crate::i18n::t;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamQuality {
    Auto,
    Original,
    High,
    Clear,
    Custom,
    Fast,
    /// Every picture exactly the desktop's pixels, over a direct LAN path
    /// only (elsewhere the host sends 原画).
    Lossless,
}

impl StreamQuality {
    /// The tier's bitrate ceiling (bps) for `screen` at `fps` (the host
    /// caps it at the screen's refresh rate); `None` for 自动 and 自定义.
    #[cfg(feature = "controller")]
    pub fn ceiling(
        self,
        screen: &super::display::RemoteScreen,
        fps: u32,
        true_color: bool,
    ) -> Option<u32> {
        use crate::media::geometry::Tier;
        let tier = match self {
            Self::Fast => Tier::P720,
            Self::Clear => Tier::P1080,
            Self::High => Tier::P1440,
            Self::Original => Tier::P2160,
            Self::Auto | Self::Custom | Self::Lossless => return None,
        };
        if screen.width == 0 || screen.height == 0 {
            return None;
        }
        let fps = if screen.refresh_hz > 0 {
            fps.min(screen.refresh_hz)
        } else {
            fps
        };
        Some(crate::media::bitrate::tier_rate(
            tier,
            (screen.width, screen.height),
            fps.max(1),
            true_color,
        ))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => t().features.stream_quality_auto,
            Self::Original => t().features.stream_quality_original,
            Self::High => t().features.stream_quality_ultra,
            Self::Clear => t().features.stream_quality_high,
            Self::Custom => t().features.stream_quality_custom,
            Self::Fast => t().features.stream_quality_low_bitrate,
            Self::Lossless => t().features.stream_quality_lossless,
        }
    }
}
