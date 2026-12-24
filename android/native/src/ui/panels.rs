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
            Typing::Direct => crate::i18n::viewer::panels_t(crate::i18n::lang()).typing_direct,
            Typing::Segment => crate::i18n::viewer::panels_t(crate::i18n::lang()).typing_segment,
        }
    }

    /// One line saying what the style does, for the row's own caption.
    pub fn note(self) -> &'static str {
        match self {
            Typing::Direct => crate::i18n::viewer::panels_t(crate::i18n::lang()).typing_direct_note,
            Typing::Segment => {
                crate::i18n::viewer::panels_t(crate::i18n::lang()).typing_segment_note
            }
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
            Self::SmartGestures => {
                crate::i18n::viewer::panels_t(crate::i18n::lang()).smart_gestures
            }
            Self::TwoFingerRight => {
                crate::i18n::viewer::panels_t(crate::i18n::lang()).two_finger_right
            }
            Self::NaturalScroll => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).natural_scroll_short
            }
            Self::SensLow => crate::i18n::settings::settings_t(crate::i18n::lang()).sens_preset_low,
            Self::SensStd => crate::i18n::settings::settings_t(crate::i18n::lang()).sens_preset_std,
            Self::SensHigh => {
                crate::i18n::settings::settings_t(crate::i18n::lang()).sens_preset_high
            }
            Self::Haptics => crate::i18n::viewer::panels_t(crate::i18n::lang()).haptics,
            Self::Settings => crate::i18n::viewer::panels_t(crate::i18n::lang()).watch_settings,
            Self::Reconnect => crate::i18n::viewer::panels_t(crate::i18n::lang()).reconnect,
            Self::Quality(tier) => tier.label(),
            Self::Audio => crate::i18n::viewer::panels_t(crate::i18n::lang()).audio,
            Self::Screens => crate::i18n::viewer::panels_t(crate::i18n::lang()).screens,
            Self::Cameras => crate::i18n::viewer::panels_t(crate::i18n::lang()).cameras,
            Self::DisplayTools => crate::i18n::viewer::panels_t(crate::i18n::lang()).display_tools,
            Self::Annotate => crate::i18n::viewer::panels_t(crate::i18n::lang()).annotate,
            Self::Files => crate::i18n::viewer::panels_t(crate::i18n::lang()).files,
            Self::Close => crate::i18n::viewer::panels_t(crate::i18n::lang()).close,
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

fn build_sections(holding: bool, _lang: crate::i18n::Lang) -> Vec<Section> {
    let display: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_display,
        readout: Readout::Stream,
        rows: Box::leak(
            vec![
                row(Box::leak(
                    vec![
                        Slot::Quality(Tier::Auto),
                        Slot::Quality(Tier::Low),
                        Slot::Quality(Tier::Standard),
                    ]
                    .into_boxed_slice(),
                )),
                row(Box::leak(
                    vec![Slot::Quality(Tier::High), Slot::Quality(Tier::Ultra)].into_boxed_slice(),
                )),
                row(Box::leak(vec![Slot::Settings].into_boxed_slice())),
            ]
            .into_boxed_slice(),
        ),
    };
    let session_tools: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_tools,
        readout: Readout::None,
        rows: Box::leak(
            vec![
                row(Box::leak(
                    vec![Slot::Audio, Slot::Screens, Slot::Cameras].into_boxed_slice(),
                )),
                row(Box::leak(
                    vec![Slot::DisplayTools, Slot::Annotate, Slot::Files].into_boxed_slice(),
                )),
            ]
            .into_boxed_slice(),
        ),
    };
    let session: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_session,
        readout: Readout::None,
        rows: Box::leak(
            vec![row(Box::leak(
                vec![Slot::Reconnect, Slot::Close].into_boxed_slice(),
            ))]
            .into_boxed_slice(),
        ),
    };
    let zoom: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_zoom,
        readout: Readout::Zoom,
        rows: Box::leak(
            vec![row(Box::leak(
                vec![
                    Slot::Zoom(ZoomPreset::Fit),
                    Slot::Zoom(ZoomPreset::Detail),
                    Slot::Zoom(ZoomPreset::Fine),
                ]
                .into_boxed_slice(),
            ))]
            .into_boxed_slice(),
        ),
    };
    let gesture_options: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_gestures,
        readout: Readout::None,
        rows: Box::leak(
            vec![row(Box::leak(
                vec![Slot::SmartGestures, Slot::TwoFingerRight, Slot::Haptics].into_boxed_slice(),
            ))]
            .into_boxed_slice(),
        ),
    };
    let trackpad: Section = Section {
        title: crate::i18n::viewer::panels_t(crate::i18n::lang()).mode_trackpad,
        readout: Readout::None,
        rows: Box::leak(
            vec![
                row(Box::leak(
                    vec![Slot::SensLow, Slot::SensStd, Slot::SensHigh].into_boxed_slice(),
                )),
                row(Box::leak(vec![Slot::NaturalScroll].into_boxed_slice())),
            ]
            .into_boxed_slice(),
        ),
    };
    if holding {
        vec![
            Section {
                title: crate::i18n::viewer::panels_t(crate::i18n::lang()).section_control_input,
                readout: Readout::Control,
                rows: Box::leak(
                    vec![
                        row(Box::leak(
                            vec![
                                Slot::Mode(gesture::Mode::Direct),
                                Slot::Mode(gesture::Mode::Trackpad),
                            ]
                            .into_boxed_slice(),
                        )),
                        row(Box::leak(
                            vec![Slot::Typing(Typing::Direct), Slot::Typing(Typing::Segment)]
                                .into_boxed_slice(),
                        )),
                    ]
                    .into_boxed_slice(),
                ),
            },
            zoom,
            gesture_options,
            trackpad,
            display,
            session_tools,
            session,
        ]
    } else {
        vec![zoom, gesture_options, display, session_tools, session]
    }
}

fn holding_sections() -> &'static [Section] {
    static ZH: std::sync::OnceLock<Vec<Section>> = std::sync::OnceLock::new();
    static EN: std::sync::OnceLock<Vec<Section>> = std::sync::OnceLock::new();
    let cell = if crate::i18n::lang().is_zh() {
        &ZH
    } else {
        &EN
    };
    cell.get_or_init(|| build_sections(true, crate::i18n::lang()))
        .as_slice()
}

fn watching_sections() -> &'static [Section] {
    static ZH: std::sync::OnceLock<Vec<Section>> = std::sync::OnceLock::new();
    static EN: std::sync::OnceLock<Vec<Section>> = std::sync::OnceLock::new();
    let cell = if crate::i18n::lang().is_zh() {
        &ZH
    } else {
        &EN
    };
    cell.get_or_init(|| build_sections(false, crate::i18n::lang()))
        .as_slice()
}

pub fn operations(holding: bool) -> &'static [Section] {
    if holding {
        holding_sections()
    } else {
        watching_sections()
    }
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
        for sheet in [holding_sections(), watching_sections()] {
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
        for sheet in [holding_sections(), watching_sections()] {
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
        let typing: Vec<_> = slots(holding_sections())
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
        assert!(
            !slots(watching_sections()).any(|slot| matches!(slot, Slot::Mode(_) | Slot::Typing(_)))
        );
        for sheet in [holding_sections(), watching_sections()] {
            let last = sheet.last().unwrap();
            assert_eq!(last.title, "会话");
            assert_eq!(last.rows[0].entries, [Slot::Reconnect, Slot::Close]);
        }
    }
}
