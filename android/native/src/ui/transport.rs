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
            Tier::Auto => crate::i18n::settings::settings_t(crate::i18n::lang()).auto,
            Tier::Low => crate::i18n::viewer::panels_t(crate::i18n::lang()).tier_low,
            Tier::Standard => crate::i18n::viewer::panels_t(crate::i18n::lang()).tier_standard,
            Tier::High => crate::i18n::viewer::panels_t(crate::i18n::lang()).tier_high,
            Tier::Ultra => crate::i18n::viewer::panels_t(crate::i18n::lang()).tier_ultra,
            Tier::Custom => crate::i18n::viewer::panels_t(crate::i18n::lang()).tier_custom,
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
            Weak::FrameRate => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).prefer_reduce_fps
            }
            Weak::Bitrate => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).prefer_reduce_bitrate
            }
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
}

impl Default for Model {
    fn default() -> Self {
        Self {
            tier: Tier::Auto,
            mbps: 20,
            fps: 60,
            weak: Weak::FrameRate,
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
