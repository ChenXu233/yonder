//! The operations available during a viewing or controlling session.
//! Keyboard and shortcut tools are available in the edge rail.

use super::gesture;
use super::transport::Tier;
use super::viewport::ZoomPreset;

/// How the phone's keyboard gets text to the host.
///
/// Two ways, and the difference is where the composing happens. 直输 opens the
/// phone's keyboard straight onto the host's caret: every character the input
/// method commits is typed there, with no field in between. 整段输入 collects
/// a string in a field of the phone's own and sends it whole — the way this
/// app started, and the way to send a sentence with a password in it without
/// watching it appear one key at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    Direct,
    Segment,
}

impl Typing {
    pub fn label(self) -> &'static str {
        match self {
            Typing::Direct => "直输",
            Typing::Segment => "整段输入",
        }
    }

    /// One line saying what the style does, for the row's own caption.
    pub fn note(self) -> &'static str {
        match self {
            Typing::Direct => "键盘直接打到远端，不经过本机输入框",
            Typing::Segment => "在输入框里写好再整段发送",
        }
    }

    pub fn code(self) -> bool {
        self == Typing::Direct
    }

    pub fn of(code: bool) -> Typing {
        if code {
            Typing::Direct
        } else {
            Typing::Segment
        }
    }
}

/// One action or choice in the operations sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Mode(gesture::Mode),
    Typing(Typing),
    Zoom(ZoomPreset),
    SmartGestures,
    TwoFingerRight,
    NaturalScroll,
    SensLow,
    SensStd,
    SensHigh,
    Haptics,
    Settings,
    Reconnect,
    Quality(Tier),
    Audio,
    Screens,
    Cameras,
    DisplayTools,
    Annotate,
    Files,
    Close,
}

impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mode(mode) => mode.label(),
            Self::Typing(typing) => typing.label(),
            Self::Zoom(preset) => preset.label(),
            Self::SmartGestures => "智能双指",
            Self::TwoFingerRight => "双指右键",
            Self::NaturalScroll => "自然滚动",
            Self::SensLow => "灵敏度 0.8×",
            Self::SensStd => "灵敏度 1.0×",
            Self::SensHigh => "灵敏度 1.5×",
            Self::Haptics => "震动反馈",
            Self::Settings => "观看设置",
            Self::Reconnect => "重新连接",
            Self::Quality(tier) => tier.label(),
            Self::Audio => "声音",
            Self::Screens => "屏幕/小窗",
            Self::Cameras => "摄像头",
            Self::DisplayTools => "显示/拓扑",
            Self::Annotate => "画笔标注",
            Self::Files => "文件传输",
            Self::Close => "断开连接",
        }
    }
}

pub struct Row {
    pub entries: &'static [Slot],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readout {
    None,
    Control,
    Stream,
    Zoom,
}

pub struct Section {
    pub title: &'static str,
    pub readout: Readout,
    pub rows: &'static [Row],
}

const fn row(entries: &'static [Slot]) -> Row {
    Row { entries }
}

const DISPLAY: Section = Section {
    title: "显示",
    readout: Readout::Stream,
    rows: &[
        row(&[
            Slot::Quality(Tier::Auto),
            Slot::Quality(Tier::Low),
            Slot::Quality(Tier::Standard),
            Slot::Quality(Tier::High),
            Slot::Quality(Tier::Ultra),
        ]),
        row(&[Slot::Settings]),
    ],
};

const SESSION_TOOLS: Section = Section {
    title: "设备与工具",
    readout: Readout::None,
    rows: &[
        row(&[Slot::Audio, Slot::Screens, Slot::Cameras]),
        row(&[Slot::DisplayTools, Slot::Annotate, Slot::Files]),
    ],
};

const SESSION: Section = Section {
    title: "会话",
    readout: Readout::None,
    rows: &[row(&[Slot::Reconnect, Slot::Close])],
};

/// Local magnification and the two-finger recognizer options: available
/// both while controlling and while only watching the picture.
const ZOOM: Section = Section {
    title: "画面缩放",
    readout: Readout::Zoom,
    rows: &[row(&[
        Slot::Zoom(ZoomPreset::Fit),
        Slot::Zoom(ZoomPreset::Detail),
        Slot::Zoom(ZoomPreset::Fine),
    ])],
};

const GESTURE_OPTIONS: Section = Section {
    title: "双指与反馈",
    readout: Readout::None,
    rows: &[row(&[
        Slot::SmartGestures,
        Slot::TwoFingerRight,
        Slot::Haptics,
    ])],
};

const TRACKPAD: Section = Section {
    title: "触控板",
    readout: Readout::None,
    rows: &[
        row(&[Slot::SensLow, Slot::SensStd, Slot::SensHigh]),
        row(&[Slot::NaturalScroll]),
    ],
};

pub const HOLDING: &[Section] = &[
    Section {
        title: "控制与输入",
        readout: Readout::Control,
        rows: &[
            row(&[
                Slot::Mode(gesture::Mode::Direct),
                Slot::Mode(gesture::Mode::Trackpad),
            ]),
            row(&[Slot::Typing(Typing::Direct), Slot::Typing(Typing::Segment)]),
        ],
    },
    ZOOM,
    GESTURE_OPTIONS,
    TRACKPAD,
    DISPLAY,
    SESSION_TOOLS,
    SESSION,
];

pub const WATCHING: &[Section] = &[ZOOM, GESTURE_OPTIONS, DISPLAY, SESSION_TOOLS, SESSION];

pub fn operations(holding: bool) -> &'static [Section] {
    if holding { HOLDING } else { WATCHING }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn slots(sheet: &[Section]) -> impl Iterator<Item = Slot> + '_ {
        sheet
            .iter()
            .flat_map(|section| section.rows)
            .flat_map(|row| row.entries)
            .copied()
    }

    #[test]
    fn each_row_has_named_unique_choices() {
        for sheet in [HOLDING, WATCHING] {
            for section in sheet {
                assert!(!section.title.is_empty());
                for row in section.rows {
                    assert!(!row.entries.is_empty());
                    for (i, slot) in row.entries.iter().enumerate() {
                        assert!(!slot.label().is_empty());
                        assert!(!row.entries[..i].contains(slot));
                    }
                }
            }
        }
    }

    #[test]
    fn all_quality_presets_and_both_typing_modes_are_available() {
        for sheet in [HOLDING, WATCHING] {
            let tiers: Vec<_> = slots(sheet)
                .filter_map(|slot| {
                    if let Slot::Quality(tier) = slot {
                        Some(tier)
                    } else {
                        None
                    }
                })
                .collect();
            assert_eq!(tiers, Tier::STRIP);
        }
        let typing: Vec<_> = slots(HOLDING)
            .filter_map(|slot| {
                if let Slot::Typing(typing) = slot {
                    Some(typing)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(typing, [Typing::Direct, Typing::Segment]);
        for typing in typing {
            assert_eq!(Typing::of(typing.code()), typing);
        }
    }

    #[test]
    fn watching_has_no_input_actions_and_session_actions_are_last() {
        assert!(!slots(WATCHING).any(|slot| matches!(slot, Slot::Mode(_) | Slot::Typing(_))));
        for sheet in [HOLDING, WATCHING] {
            let last = sheet.last().unwrap();
            assert_eq!(last.title, "会话");
            assert_eq!(last.rows[0].entries, [Slot::Reconnect, Slot::Close]);
        }
    }
}
