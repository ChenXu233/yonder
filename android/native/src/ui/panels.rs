//! What the operations sheet offers, section by section.
//!
//! The sheet is written down as data rather than drawn as a pile of chips, for
//! two reasons. One: the places a remote console keeps its settings are the
//! places a user already looks — 控制, 显示, 更多 — and a table makes that order
//! something a reader can check. Two: a feature this phone cannot do yet still
//! gets its place on the sheet, dimmed and named, instead of being forgotten
//! until it is written. An entry is either live or reserved, and the drawing
//! code only ever asks which.

use super::gesture;
use super::transport::Tier;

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

/// Features a remote console has a place for and this controller does not have
/// yet. Naming them here keeps the sheet's shape from drifting: when one is
/// built, its entry becomes live and nothing else moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserved {
    /// Send a file to the host and back.
    FileTransfer,
    /// Ask the host's display to turn, instead of turning the phone.
    RotateScreen,
    /// Play the host's sound on the phone.
    Audio,
    /// Watch without the control token at all.
    WatchOnly,
    /// Send the phone's keys through the host's key map.
    KeyMapping,
    /// Keep the picture in a small window over other apps.
    MiniWindow,
    /// Two-way clipboard.
    ClipboardSync,
}

impl Reserved {
    pub fn label(self) -> &'static str {
        match self {
            Reserved::FileTransfer => "文件传输",
            Reserved::RotateScreen => "旋转屏幕",
            Reserved::Audio => "声音",
            Reserved::WatchOnly => "仅观看",
            Reserved::KeyMapping => "按键映射",
            Reserved::MiniWindow => "小窗模式",
            Reserved::ClipboardSync => "剪贴板同步",
        }
    }
}

/// One thing a row offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// One of the two ways a finger drives the host's pointer.
    Mode(gesture::Mode),
    /// One of the two ways the keyboard gets text across.
    Typing(Typing),
    /// Open the phone's keyboard in the chosen style.
    Keyboard,
    /// Open the shortcut keys, with their latching modifiers.
    Shortcuts,
    /// The viewing settings page.
    Settings,
    /// Show or hide the host's cursor in the picture.
    Cursor,
    /// Start this session over.
    Reconnect,
    /// One of the stream's tiers.
    Quality(Tier),
    /// End the session and go back to the device's page.
    Close,
    /// A place kept for something not built yet.
    Reserved(Reserved),
}

impl Slot {
    /// Whether the entry does something when tapped.
    pub fn is_live(self) -> bool {
        !matches!(self, Slot::Reserved(_))
    }
}

/// One row of the sheet: chips laid out beside each other.
pub struct Row {
    pub entries: &'static [Slot],
}

/// What each chip says. Kept beside the slot rather than inside it so a
/// reserved entry can be named without a slot that pretends to work.
impl Slot {
    pub fn label(self) -> &'static str {
        match self {
            Slot::Mode(mode) => mode.label(),
            Slot::Typing(typing) => typing.label(),
            Slot::Keyboard => "键盘",
            Slot::Shortcuts => "快捷键",
            Slot::Settings => "观看设置",
            Slot::Cursor => "显隐光标",
            Slot::Reconnect => "重连",
            Slot::Quality(tier) => tier.label(),
            Slot::Close => "断开连接",
            Slot::Reserved(reserved) => reserved.label(),
        }
    }
}

/// What the heading of a section says on its right: a live readout the sheet
/// fills in, or a fixed note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readout {
    None,
    /// 控制中 / 请求中… / 观看中
    Control,
    /// 超清 · 60 FPS, and the host's ceiling beside it.
    Stream,
    /// The keyboard style in force.
    Typing,
    Fixed(&'static str),
}

/// One section: a heading and its rows.
pub struct Section {
    pub title: &'static str,
    pub readout: Readout,
    pub rows: &'static [Row],
}

const fn row(entries: &'static [Slot]) -> Row {
    Row { entries }
}

/// The sheet while the control token is held: everything a controller can do.
pub const HOLDING: &[Section] = &[
    Section {
        title: "控制",
        readout: Readout::Control,
        rows: &[
            row(&[
                Slot::Mode(gesture::Mode::Direct),
                Slot::Mode(gesture::Mode::Trackpad),
            ]),
            row(&[Slot::Keyboard, Slot::Shortcuts]),
            row(&[
                Slot::Reserved(Reserved::RotateScreen),
                Slot::Reserved(Reserved::FileTransfer),
            ]),
        ],
    },
    Section {
        title: "输入",
        readout: Readout::Typing,
        rows: &[row(&[
            Slot::Typing(Typing::Direct),
            Slot::Typing(Typing::Segment),
        ])],
    },
    Section {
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
            row(&[Slot::Cursor, Slot::Settings, Slot::Reconnect]),
        ],
    },
    Section {
        title: "更多",
        readout: Readout::None,
        rows: &[
            row(&[
                Slot::Reserved(Reserved::Audio),
                Slot::Reserved(Reserved::WatchOnly),
            ]),
            row(&[
                Slot::Reserved(Reserved::KeyMapping),
                Slot::Reserved(Reserved::MiniWindow),
            ]),
            row(&[Slot::Reserved(Reserved::ClipboardSync)]),
        ],
    },
    Section {
        title: "会话",
        readout: Readout::None,
        rows: &[row(&[Slot::Close])],
    },
];

/// The sheet while only watching: the stream's own choices, and the places
/// that would need a control token stay dimmed — watching and controlling are
/// two different connections, so nothing here can be the way into one.
pub const WATCHING: &[Section] = &[
    Section {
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
            row(&[Slot::Cursor, Slot::Settings, Slot::Reconnect]),
        ],
    },
    Section {
        title: "更多",
        readout: Readout::None,
        rows: &[
            row(&[
                Slot::Reserved(Reserved::Audio),
                Slot::Reserved(Reserved::FileTransfer),
            ]),
            row(&[Slot::Reserved(Reserved::MiniWindow)]),
        ],
    },
    Section {
        title: "会话",
        readout: Readout::None,
        rows: &[row(&[Slot::Close])],
    },
];

/// The sheet for a session that holds the control token.
pub fn operations(holding: bool) -> &'static [Section] {
    if holding { HOLDING } else { WATCHING }
}

/// How many rows the sheet needs, for a caller that must size it first.
pub fn rows(sections: &[Section]) -> usize {
    sections.iter().map(|section| section.rows.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every chip says something, and no two chips in a row are the same
    /// choice twice.
    #[test]
    fn every_chip_is_named_and_a_row_offers_each_choice_once() {
        for sheet in [HOLDING, WATCHING] {
            for section in sheet {
                assert!(!section.title.is_empty());
                for row in section.rows {
                    assert!(!row.entries.is_empty(), "{}", section.title);
                    let mut seen: Vec<_> = row.entries.to_vec();
                    let count = seen.len();
                    seen.sort_by_key(|slot| format!("{slot:?}"));
                    seen.dedup();
                    assert_eq!(seen.len(), count, "{}: a row repeats a chip", section.title);
                    for slot in row.entries {
                        assert!(!slot.label().is_empty());
                    }
                }
            }
        }
    }

    /// The tier strip in the sheet is the one the viewer has always offered,
    /// and a custom bitrate is not among them: it needs a number a chip cannot
    /// take, and lives on the settings page.
    #[test]
    fn the_sheet_offers_every_tier_but_custom() {
        let tiers: Vec<_> = HOLDING
            .iter()
            .flat_map(|section| section.rows)
            .flat_map(|row| row.entries)
            .filter_map(|slot| match slot {
                Slot::Quality(tier) => Some(*tier),
                _ => None,
            })
            .collect();
        assert_eq!(tiers, Tier::STRIP.to_vec());
    }

    /// A reserved entry is never a working button: that is what keeps a kept
    /// place from looking like a feature.
    #[test]
    fn a_kept_place_is_marked_as_one() {
        let mut reserved = 0;
        for sheet in [HOLDING, WATCHING] {
            for slot in sheet
                .iter()
                .flat_map(|section| section.rows)
                .flat_map(|row| row.entries)
            {
                match slot {
                    Slot::Reserved(_) => {
                        reserved += 1;
                        assert!(!slot.is_live());
                    }
                    other => assert!(other.is_live()),
                }
            }
        }
        assert!(
            reserved >= 4,
            "the sheet keeps places for {reserved} entries"
        );
    }

    /// Both keyboard styles are offered while controlling, and the sheet says
    /// which one is in force.
    #[test]
    fn the_sheet_offers_both_keyboard_styles() {
        let typing: Vec<_> = HOLDING
            .iter()
            .flat_map(|section| section.rows)
            .flat_map(|row| row.entries)
            .filter_map(|slot| match slot {
                Slot::Typing(typing) => Some(*typing),
                _ => None,
            })
            .collect();
        assert_eq!(typing, vec![Typing::Direct, Typing::Segment]);
        assert_eq!(Typing::of(Typing::Direct.code()), Typing::Direct);
        assert_eq!(Typing::of(Typing::Segment.code()), Typing::Segment);
        assert_ne!(Typing::Direct.label(), Typing::Segment.label());
        assert_ne!(Typing::Direct.note(), Typing::Segment.note());
    }

    /// Watching keeps the stream's choices and offers no way into control: the
    /// two are separate connections, so the sheet must not pretend otherwise.
    #[test]
    fn watching_offers_the_stream_and_nothing_it_could_not_do() {
        let live: Vec<_> = WATCHING
            .iter()
            .flat_map(|section| section.rows)
            .flat_map(|row| row.entries)
            .filter(|slot| slot.is_live())
            .collect();
        assert!(live.iter().any(|slot| matches!(slot, Slot::Close)));
        assert!(
            !live
                .iter()
                .any(|slot| matches!(slot, Slot::Mode(_) | Slot::Keyboard | Slot::Shortcuts)),
            "watching awaits a control token it never asks for"
        );
        assert!(rows(WATCHING) < rows(HOLDING));
    }
}
