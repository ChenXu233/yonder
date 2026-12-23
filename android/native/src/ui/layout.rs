//! Where everything on the viewer sits, and which part of the screen answers
//! to it.
//!
//! These rules live apart from the painting for one reason: the boxes below
//! decide whether a finger reaches the remote desktop or a tool drawn over it.
//! Painting a tool in one place and hit-testing it in another is the bug this
//! module cannot have. Everything is plain arithmetic over `Rect`, so it is
//! checked without a device.
//!
//! A remote console is the reference for the arrangement: the connection's
//! own numbers in the top corner, the tools down the right edge, and a sheet
//! of sections that opens beside the tools and slides away again. A phone held
//! upright has black bands above and below the picture, so it puts the same
//! tools in the lower band and hangs the way out and the device's name in the
//! upper one; a panel held on its side has no bands at all, so it keeps the
//! tools in the side band and leaves the desktop alone.

use egui::{Pos2, Rect, Vec2, pos2, vec2};

/// The width of the tool rail at the right edge.
pub const RAIL: f32 = 56.0;
/// One tool: a finger, not a mouse.
pub const CELL: f32 = 56.0;
/// Between the rail and the sheet it opened.
pub const GAP: f32 = 8.0;
/// The padding inside a sheet.
pub const PAD: f32 = 12.0;
/// One row of the operations sheet.
pub const ROW: f32 = 48.0;
/// A caption line, or the readout under a heading.
pub const CAPTION: f32 = 20.0;
/// The bar above the picture: the way out and the device's name (≥48 dp touch height).
pub const BAR: f32 = 48.0;
/// How wide the operations sheet may grow.
pub const SHEET_MAX: f32 = 274.0;
/// The narrowest a tool cell or handle may be drawn (≥48 dp touch target).
pub const TOOL_MIN: f32 = 48.0;

/// Which sheet is open, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sheet {
    Operations,
    Shortcuts,
}

/// What the viewer has room to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// A tall screen: the bar in the upper band, the rail in the lower band,
    /// the sheet beside the rail.
    Column,
    /// A wide screen: no bar above the picture, the rail in the side band,
    /// the sheet beside it.
    Strip,
}

impl Style {
    /// The shape a screen asks for. A screen no wider than it is tall is a
    /// phone in the hand; anything wider is a panel, like the one a remote
    /// console draws on.
    pub fn of(area: Rect) -> Style {
        if area.width() > area.height() * 1.15 {
            Style::Strip
        } else {
            Style::Column
        }
    }

    pub fn is_strip(self) -> bool {
        self == Style::Strip
    }
}

/// The picture, letterboxed into `area` at its own aspect ratio: the picture
/// is never stretched, because a stretched remote desktop misplaces the
/// cursor and makes text unreadable.
pub fn picture_rect(area: Rect, size: Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let drawn = size * scale;
    Rect::from_center_size(area.center(), drawn)
}

/// What the viewer knows before it lays anything out.
#[derive(Clone, Copy, Debug)]
pub struct Input {
    /// The whole panel.
    pub area: Rect,
    /// The picture's own size, when one has arrived. Zero before the first
    /// frame.
    pub size: Vec2,
    /// Whether the controls are up at all.
    pub chrome: bool,
    /// How many tools the rail carries: a connecting session has fewer.
    pub tools: usize,
    pub sheet: Option<Sheet>,
    /// How tall the open sheet's content wants to be. The layout keeps it on
    /// screen; the sheet itself scrolls what will not fit.
    pub sheet_height: f32,
}

/// Everything the viewer draws, in points.
#[derive(Clone, Debug)]
pub struct Layout {
    pub area: Rect,
    /// Safe rectangle (in points, `area`'s coordinate space) that chrome
    /// controls are laid out inside. Defaults to `area` in `Layout::new`.
    pub safe: Rect,
    /// Where the picture is.
    pub target: Rect,
    pub style: Style,
    pub chrome: bool,
    /// The bar above the picture: the way out, the device's name and the
    /// connection's numbers. Only when there is a band to hold it.
    pub bar: Option<Rect>,
    /// The button in the bar that leaves the viewer.
    pub back: Option<Rect>,
    /// The tool rail at the right edge.
    pub rail: Option<Rect>,
    /// The handle shown while the tools are away.
    pub handle: Option<Rect>,
    /// The open sheet.
    pub sheet: Option<Rect>,
    /// The readout drawn over the picture (the connection's own numbers). Not
    /// a control, but a tap on it must not reach the desktop behind it.
    pub readout: Option<Rect>,
    /// Resident status capsules (W-11 control capsule; W-12 may add more).
    /// Every rect here is part of `regions()`/`contains()` so touches never
    /// pass through to the remote canvas.
    pub capsules: Vec<Rect>,
}

/// One unified safe rectangle for HUD chrome from four edge inset thicknesses
/// (already in points). No margin is stacked a second time: callers pass each
/// edge's final thickness once.
pub fn viewer_hud_safe_rect(
    area: Rect,
    top_pt: f32,
    bottom_pt: f32,
    left_pt: f32,
    right_pt: f32,
) -> Rect {
    let l = (area.left() + left_pt.max(0.0)).min(area.right());
    let t = (area.top() + top_pt.max(0.0)).min(area.bottom());
    let r = (area.right() - right_pt.max(0.0)).max(l);
    let b = (area.bottom() - bottom_pt.max(0.0)).max(t);
    Rect::from_min_max(pos2(l, t), pos2(r, b))
}

fn safe_top_margin_id() -> egui::Id {
    egui::Id::new("yonder-viewer-safe-top-margin-pt")
}

/// Stores the top safe inset (status bar / cutout, in points) for the viewer HUD.
pub fn set_safe_top_margin(ctx: &egui::Context, top_pt: f32) {
    ctx.data_mut(|d| d.insert_temp(safe_top_margin_id(), top_pt.max(0.0)));
}

/// Reads the top safe inset (points) for the viewer HUD; zero by default.
pub fn safe_top_margin(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(safe_top_margin_id()).unwrap_or(0.0))
}

impl Layout {
    /// Default constructor over `input.area`; production viewer uses `new_in_safe_area`.
    #[allow(dead_code)] // Used by tests/preview and kept for downstream callers.
    pub fn new(input: Input) -> Layout {
        Self::build(input, input.area)
    }

    /// Lays out chrome controls inside `safe` (top/left/right/bottom safe area),
    /// while `target` and hit-test `area` stay relative to `input.area`.
    pub fn new_in_safe_area(input: Input, safe: Rect) -> Layout {
        Self::build(input, safe)
    }

    fn build(input: Input, safe: Rect) -> Layout {
        let target = picture_rect(input.area, input.size);
        let style = Style::of(input.area);
        let mut layout = Layout {
            area: input.area,
            safe,
            target,
            style,
            chrome: input.chrome,
            bar: None,
            back: None,
            rail: None,
            handle: None,
            sheet: None,
            readout: None,
            capsules: Vec::new(),
        };
        if !input.area.is_positive() || !safe.is_positive() {
            return layout;
        }
        if !input.chrome || input.tools == 0 {
            layout.handle = Some(layout.handle_rect());
            return layout;
        }
        layout.bar = layout.bar_rect();
        layout.back = layout
            .bar
            .map(|bar| Rect::from_min_size(bar.min, vec2(BAR, bar.height())));
        layout.rail = Some(layout.rail_rect(input.tools));
        layout.sheet = layout.sheet_rect(input.sheet, input.sheet_height);
        layout
    }

    /// Register a resident capsule rect so `regions()`, `contains()` and
    /// `covers()` (and therefore `drive()` and trackpad `ui_rects`) exclude it.
    pub fn add_capsule(&mut self, rect: Rect) {
        if rect.is_positive() {
            self.capsules.push(rect);
        }
    }

    /// The rectangles currently drawn by the viewer (including capsules).
    pub fn regions(&self) -> impl Iterator<Item = Rect> + '_ {
        [self.bar, self.rail, self.handle, self.sheet, self.readout]
            .into_iter()
            .flatten()
            .chain(self.capsules.iter().copied())
    }

    /// Whether any visible control overlaps the given rectangle.
    pub fn covers(&self, rect: Rect) -> bool {
        self.regions()
            .any(|part| part.is_positive() && part.intersect(rect).area() > 0.5)
    }

    /// The handle shown while the tools are away: inside `safe`, ≥48 dp wide.
    fn handle_rect(&self) -> Rect {
        let (width, height) = (TOOL_MIN, 64.0);
        Rect::from_min_size(
            pos2(
                self.safe.right() - width,
                self.safe.center().y - height * 0.5,
            ),
            vec2(width, height),
        )
    }

    /// The band above the picture, when there is one deep enough to hold the
    /// bar inside `safe`. A panel on its side has no such band: the desktop owns
    /// the height, and a bar across the top would sit on the remote title bar.
    fn bar_rect(&self) -> Option<Rect> {
        (self.target.top() - self.safe.top() >= BAR).then(|| {
            Rect::from_min_max(
                self.safe.left_top(),
                pos2(self.safe.right(), self.safe.top() + BAR),
            )
        })
    }

    /// The rail: the tools, in the band the picture leaves free, inside `safe`.
    ///
    /// Vertically centred in the lower band (portrait) or in `safe` (a panel on
    /// its side). When the picture fills the panel edge to edge there is no
    /// band, and the rail lies over the picture's own edge.
    fn rail_rect(&self, tools: usize) -> Rect {
        let length = CELL * tools as f32;
        let band = (self.safe.bottom() - self.target.bottom()).max(0.0);
        let hold = band >= length;
        let center = if hold && !self.style.is_strip() {
            self.target.bottom() + band * 0.5
        } else {
            self.safe.center().y
        };
        Rect::from_min_size(
            pos2(
                self.safe.right() - RAIL,
                (center - length * 0.5).clamp(
                    self.safe.top(),
                    (self.safe.bottom() - length).max(self.safe.top()),
                ),
            ),
            vec2(RAIL, length),
        )
    }

    /// The sheet: beside the rail, never over it, and inside `safe`.
    fn sheet_rect(&self, sheet: Option<Sheet>, sheet_height: f32) -> Option<Rect> {
        sheet?;
        let rail = self.rail?;
        let right = rail.left() - GAP;
        let width = (right - self.safe.left()).clamp(0.0, SHEET_MAX);
        let height = (sheet_height + 2.0 * PAD).min(self.safe.height());
        let top = (self.safe.center().y - height * 0.5)
            .min(self.safe.bottom() - height)
            .max(self.safe.top());
        Some(Rect::from_min_size(
            pos2(right - width, top),
            vec2(width, height),
        ))
    }

    /// Whether a finger at `pos` lands on the controls instead of the desktop.
    pub fn contains(&self, pos: Pos2) -> bool {
        self.regions().any(|rect| rect.contains(pos))
    }

    /// The `index`th tool of the rail.
    pub fn tool(&self, index: usize, tools: usize) -> Rect {
        let Some(rail) = self.rail else {
            return Rect::NOTHING;
        };
        let _ = tools;
        Rect::from_min_size(
            pos2(
                rail.left() + (RAIL - TOOL_MIN) * 0.5,
                rail.top() + CELL * index as f32 + (CELL - TOOL_MIN) * 0.5,
            ),
            vec2(TOOL_MIN, TOOL_MIN),
        )
    }

    /// How deep the band under the picture is: what a viewer has to slide a
    /// readout into without touching the desktop.
    pub fn lower_band(&self) -> f32 {
        (self.area.bottom() - self.target.bottom()).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(width, height))
    }

    fn build(panel: Rect, size: Vec2, chrome: bool, tools: usize) -> Layout {
        Layout::new(Input {
            area: panel,
            size,
            chrome,
            tools,
            sheet: None,
            sheet_height: 300.0,
        })
    }

    /// The picture keeps its aspect ratio inside the panel: a phone is not
    /// always the shape of the remote desktop.
    #[test]
    fn the_picture_is_letterboxed_not_stretched() {
        let panel = area(400.0, 800.0);
        let drawn = picture_rect(panel, vec2(1920.0, 1080.0));
        assert!((drawn.width() - 400.0).abs() < 0.01);
        assert!((drawn.height() - 225.0).abs() < 0.01);
        assert!((drawn.center().y - 400.0).abs() < 0.01);
    }

    #[test]
    fn a_taller_picture_fits_the_height() {
        let panel = area(1600.0, 600.0);
        let drawn = picture_rect(panel, vec2(1024.0, 768.0));
        assert!((drawn.height() - 600.0).abs() < 0.01);
        assert!((drawn.width() - 800.0).abs() < 0.01);
        assert!((drawn.center().x - 800.0).abs() < 0.01);
    }

    #[test]
    fn an_unknown_picture_size_fills_the_panel() {
        let panel = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 800.0));
        assert_eq!(picture_rect(panel, Vec2::ZERO), panel);
    }

    /// A phone held upright is a column; a panel is a strip.
    #[test]
    fn the_shape_of_the_screen_picks_the_style() {
        assert_eq!(Style::of(area(411.0, 891.0)), Style::Column);
        assert_eq!(Style::of(area(891.0, 411.0)), Style::Strip);
        assert_eq!(Style::of(area(1280.0, 800.0)), Style::Strip);
        assert_eq!(Style::of(area(800.0, 1280.0)), Style::Column);
    }

    /// A phone's tools live in the band under the picture, and its bar in the
    /// band above: the desktop is the picture's alone.
    #[test]
    fn the_bands_keep_the_tools_off_a_portrait_desktop() {
        let panel = area(411.0, 891.0);
        let layout = build(panel, vec2(1920.0, 1080.0), true, 4);
        assert!(!layout.covers(layout.target), "{layout:?}");
        let bar = layout.bar.expect("a phone has a band for the bar");
        assert!(bar.bottom() <= layout.target.top());
        let rail = layout.rail.expect("rail");
        assert!(rail.top() >= layout.target.bottom());
    }

    /// A panel on its side keeps its tools in the side band, and puts no bar
    /// over the remote window's own title bar.
    #[test]
    fn a_panel_on_its_side_keeps_the_tools_in_the_side_band() {
        let panel = area(891.0, 411.0);
        let layout = build(panel, vec2(1920.0, 1080.0), true, 4);
        assert!(
            layout.bar.is_none(),
            "no band above the picture on its side"
        );
        assert!(!layout.covers(layout.target), "{layout:?}");
        let rail = layout.rail.expect("rail");
        assert!(rail.left() >= layout.target.right());
        assert_eq!(rail.right(), panel.right());
    }

    /// Every tool is a finger's size and agrees with the hit test that decides
    /// whether a touch reaches the desktop.
    #[test]
    fn every_tool_is_touch_sized_and_hit_testable() {
        for panel in [area(891.0, 411.0), area(411.0, 891.0)] {
            let layout = build(panel, vec2(1920.0, 1080.0), true, 4);
            for index in 0..4 {
                let cell = layout.tool(index, 4);
                assert!(
                    cell.width() >= TOOL_MIN && cell.height() >= TOOL_MIN,
                    "tool {index} on {panel:?} came out {cell:?}"
                );
                assert!(layout.contains(cell.center()));
                // The tools do not overlap each other.
                for other in (index + 1)..4 {
                    assert_eq!(cell.intersect(layout.tool(other, 4)).area(), 0.0);
                }
            }
            let rail = layout.rail.expect("rail");
            assert_eq!(rail.height(), 4.0 * CELL);
        }
    }

    /// Folded away, only the handle is left, and a finger on the picture goes
    /// through to the desktop.
    #[test]
    fn the_folded_handle_is_the_only_control_left() {
        let panel = area(891.0, 411.0);
        let open = build(panel, vec2(1920.0, 1080.0), true, 4);
        let folded = build(panel, vec2(1920.0, 1080.0), false, 4);
        let handle = folded.handle.expect("handle");
        assert!(folded.contains(handle.center()));
        assert!(folded.bar.is_none() && folded.rail.is_none());
        assert!(!folded.contains(panel.center()));
        assert!(!folded.contains(open.tool(0, 4).center()));
    }

    /// The sheet opens beside the rail, never over it, and stays on screen.
    #[test]
    fn the_sheet_opens_beside_the_rail_not_over_it() {
        for panel in [area(891.0, 411.0), area(411.0, 891.0)] {
            for sheet in [Sheet::Operations, Sheet::Shortcuts] {
                let layout = Layout::new(Input {
                    area: panel,
                    size: vec2(1920.0, 1080.0),
                    chrome: true,
                    tools: 4,
                    sheet: Some(sheet),
                    sheet_height: 300.0,
                });
                let pane = layout.sheet.expect("sheet");
                let rail = layout.rail.expect("rail");
                assert_eq!(pane.intersect(rail).area(), 0.0, "{pane:?} over {rail:?}");
                assert_eq!(pane.intersect(panel).area(), pane.area(), "{pane:?}");
                assert!(pane.right() <= rail.left());
                assert!(layout.contains(pane.center()));
            }
        }
    }

    /// A camera-shaped picture fills the panel edge to edge; the tools still
    /// find the edge and stay a finger's size.
    #[test]
    fn a_picture_that_fills_the_panel_still_leaves_a_rail() {
        let panel = area(411.0, 891.0);
        let layout = build(panel, vec2(1080.0, 2340.0), true, 4);
        let rail = layout.rail.expect("rail");
        assert_eq!(rail.right(), panel.right());
        assert!(rail.width() >= TOOL_MIN);
        for index in 0..4 {
            assert!(layout.tool(index, 4).height() >= TOOL_MIN);
        }
    }
    #[test]
    fn the_whole_rail_fits_even_when_the_lower_band_is_short() {
        for area in [area(360., 800.), area(320., 640.), area(640., 360.)] {
            for size in [vec2(1080., 1920.), vec2(1920., 1080.)] {
                let layout = build(area, size, true, 4);
                assert!(area.contains_rect(layout.rail.unwrap()));
                for index in 0..4 {
                    assert!(area.contains_rect(layout.tool(index, 4)));
                }
            }
        }
    }

    #[test]
    fn readouts_and_rails_only_block_their_own_rectangles() {
        for panel in [area(411., 891.), area(891., 411.)] {
            let mut layout = build(panel, vec2(1920., 1080.), true, 4);
            let info = Rect::from_min_size(panel.min, vec2(90., 60.));
            layout.readout = Some(info);
            assert!(layout.contains(info.center()));
            assert!(layout.contains(layout.rail.unwrap().center()));
            assert!(!layout.contains(layout.target.center()));
        }
    }
}
