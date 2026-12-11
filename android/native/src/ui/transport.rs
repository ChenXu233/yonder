//! What a screen needs to know about the stream, in the words a screen shows.
//!
//! The UI modules are plain egui and build off device too (the preview tool
//! renders them without the protocol crate). They therefore read this view of
//! the transport, which the app fills from the saved settings and the host's
//! `StreamState`; the wire types stay in [`crate::session`].

/// A quality tier, as the settings and the viewer offer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Auto,
    Low,
    Standard,
    High,
    Ultra,
    Custom,
}

impl Tier {
    /// The tiers, worst first.
    pub const ALL: [Tier; 6] = [
        Tier::Auto,
        Tier::Low,
        Tier::Standard,
        Tier::High,
        Tier::Ultra,
        Tier::Custom,
    ];
    /// The tiers the viewer's strip offers: everything but a custom bitrate,
    /// which needs a number a strip cannot take.
    pub const STRIP: [Tier; 5] = [
        Tier::Auto,
        Tier::Low,
        Tier::Standard,
        Tier::High,
        Tier::Ultra,
    ];
    /// The tier's name, in the words the desktop's menu uses.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Auto => "自动",
            Tier::Low => "流畅",
            Tier::Standard => "高清",
            Tier::High => "超清",
            Tier::Ultra => "原画",
            Tier::Custom => "自定义",
        }
    }
    /// What the tier caps the picture at.
    pub fn detail(self) -> &'static str {
        match self {
            Tier::Auto => "由被控端按当前带宽决定，链路变化时自动调整。",
            Tier::Low => "最高 1280 × 720。",
            Tier::Standard => "最高 1920 × 1080。",
            Tier::High => "最高 2560 × 1440。",
            Tier::Ultra => "最高 3840 × 2160。",
            Tier::Custom => "原始分辨率，码率由下方决定。",
        }
    }
    pub fn code(self) -> i32 {
        match self {
            Tier::Auto => 0,
            Tier::Low => 1,
            Tier::Standard => 2,
            Tier::High => 3,
            Tier::Ultra => 4,
            Tier::Custom => 5,
        }
    }
    pub fn of(code: i32) -> Tier {
        match code {
            1 => Tier::Low,
            2 => Tier::Standard,
            3 => Tier::High,
            4 => Tier::Ultra,
            5 => Tier::Custom,
            _ => Tier::Auto,
        }
    }
}

/// What gives way on a weak link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weak {
    Bitrate,
    FrameRate,
}

impl Weak {
    pub fn label(self) -> &'static str {
        match self {
            Weak::FrameRate => "优先降低帧率",
            Weak::Bitrate => "优先降低码率",
        }
    }
    pub fn code(self) -> i32 {
        match self {
            Weak::Bitrate => 0,
            Weak::FrameRate => 1,
        }
    }
    pub fn of(code: i32) -> Weak {
        match code {
            0 => Weak::Bitrate,
            _ => Weak::FrameRate,
        }
    }
}

/// One device's viewing choices, as a screen edits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub tier: Tier,
    /// The custom tier's ceiling, Mbps.
    pub mbps: u32,
    /// 0: follow the screen.
    pub fps: u32,
    pub weak: Weak,
    pub cursor: bool,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            tier: Tier::Auto,
            mbps: 20,
            fps: 60,
            weak: Weak::FrameRate,
            cursor: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The codes are the protocol's: 0..5 for tiers, 0/1 for weak-network.
    #[test]
    fn the_codes_are_the_protocol_enums() {
        for tier in Tier::ALL {
            assert_eq!(Tier::of(tier.code()), tier);
        }
        assert_eq!(Weak::of(Weak::Bitrate.code()), Weak::Bitrate);
        assert_eq!(Weak::of(Weak::FrameRate.code()), Weak::FrameRate);
        assert_eq!(
            Tier::of(9),
            Tier::Auto,
            "an unknown tier reads as automatic"
        );
    }

    /// Every tier the settings page offers has its own words.
    #[test]
    fn every_tier_has_its_own_name() {
        let mut names: Vec<_> = Tier::ALL.into_iter().map(Tier::label).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    /// The viewer's strip leaves the custom tier out: it needs a bitrate the
    /// strip cannot ask for.
    #[test]
    fn the_strip_offers_every_tier_but_custom() {
        assert!(!Tier::STRIP.contains(&Tier::Custom));
        assert_eq!(Tier::STRIP.len(), 5);
    }
}
