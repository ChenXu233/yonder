//! The stream always owns the full viewport. Only the visible edge tools and
//! their open sheet intercept input; the trackpad pointer belongs to the
//! stream.
//!
//! Where those tools sit is [`super::layout`]'s business, and what the sheet
//! offers is [`super::panels`]'s. This module paints what those two decide and
//! turns a finger into the host's keyboard and mouse.

use egui::{
    Align2, Color32, CornerRadius, Event, FontId, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, TouchPhase, Vec2, pos2, vec2,
};

use super::gesture::{self, Action, Gesture};
use super::icons::{Icon, paint_icon};
use super::keys;
use super::layout::{self, Layout, Sheet};
use super::panels::{self, Section, Slot, Typing};
use super::theme::{self, ACCENT_LIGHT, MUTED, SMALL, TEXT, TINY};
use super::transport::Tier;
use super::viewport::{Viewport, ZoomPreset};

/// What the viewer's controls asked for.
#[derive(Default)]
pub struct ViewerAction {
    pub close: bool,
    pub settings: bool,
    pub reconnect: bool,
    /// A tier picked from the 显示 section.
    pub quality: Option<Tier>,
    /// The other way of driving, from the 直接触控 / 触控板 chip.
    pub toggle_mode: bool,
    pub zoom_preset: Option<ZoomPreset>,
    pub toggle_smart_gestures: bool,
    pub toggle_two_finger_right: bool,
    pub toggle_haptics: bool,
    pub haptic_events: Vec<gesture::Haptic>,
    /// The other way of getting text across, from the 直输 / 整段输入 chip.
    pub typing: Option<Typing>,
    /// A key chip, by HID usage: sent with whatever modifiers are latched.
    pub key: Option<u32>,
    /// A modifier chip: latches on or off.
    pub toggle_modifier: Option<u32>,
    /// Open the phone’s keyboard, in the style the viewer is set to.
    pub keyboard: bool,
    pub audio: bool,
    pub screens: bool,
    pub cameras: bool,
    pub display_tools: bool,
    pub annotate: bool,
    pub files: bool,
    /// Keep the HUD timer alive while a control is in use.
    pub interacting: bool,
}

/// Everything the viewer draws from.
pub struct Picture<'a> {
    pub texture: Option<&'a egui::TextureHandle>,
    pub size: egui::Vec2,
    pub connecting: bool,
    pub status: &'a str,
    /// One short line per live metric. Empty until data is available.
    pub stats: &'a str,
    /// What the stream is, as the app words it ("高清 · 60 FPS").
    pub summary: &'a str,
    /// The best tier the host offers, already named; empty when unknown.
    pub limit: &'a str,
    /// The tier the sheet marks as chosen.
    pub held: Tier,
    /// How the phone’s keyboard gets what it types across.
    pub typing: Typing,
    pub error: &'a str,
    /// When false, only the edge handle remains.
    pub chrome: bool,
    pub alias: String,
    /// What the host granted and who holds the control token.
    pub control: Control,
    /// The 触控板 pointer, normalized to the picture. Drawn only while the
    /// token is held in that mode: a finger cannot see where it is aiming.
    pub cursor: Option<egui::Pos2>,
    pub zoom: f32,
    pub smart_gestures: bool,
    pub two_finger_right: bool,
    pub haptics: bool,
    /// The modifiers latched on the key bar, so the chips can say so.
    pub latched: &'a [u32],
}

/// The control token as this viewer sees it, in the viewer's own words.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// Watching, asking, holding, or refused with a reason.
    pub state: ControlState,
    /// Whether the device was shared for control at all.
    pub granted: bool,
    /// Somebody else holds the token; the sentence names them.
    pub held_by: Option<String>,
    /// How the fingers drive the host's pointer.
    pub mode: gesture::Mode,
}

/// The state the viewer paints itself in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlState {
    Viewing,
    Asking,
    Holding,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            state: ControlState::Viewing,
            granted: true,
            held_by: None,
            mode: gesture::Mode::Direct,
        }
    }
}

impl Control {
    pub fn holding(&self) -> bool {
        self.state == ControlState::Holding && self.blocked().is_none()
    }

    /// Why control is not available, in one sentence; empty when it is.
    pub fn blocked(&self) -> Option<&str> {
        if !self.granted {
            return Some("这台设备没有共享键鼠控制");
        }
        self.held_by.as_deref()
    }

    /// What the bar says about the token, in one word.
    fn word(&self) -> &'static str {
        match self.state {
            ControlState::Holding if self.holding() => "控制中",
            ControlState::Asking => "请求中…",
            _ => "观看中",
        }
    }
}

/// Mouse buttons are wire masks, not egui indexes. Capture a press where it
/// started: a local drag must not reach the host, and a remote drag must send
/// its release even over a tool, in the letterbox, or after focus loss.
#[derive(Clone, Default)]
struct Mouse {
    at: Option<Pos2>,
    held: u32,
    local: u32,
}

const BUTTONS: [u32; 5] = [gesture::LEFT, gesture::RIGHT, 16, 32, 64];

impl Mouse {
    fn release(&mut self, out: &mut Vec<Action>) {
        for button in BUTTONS {
            if self.held & button != 0 {
                out.push(Action::Button {
                    button,
                    down: false,
                });
            }
        }
        *self = Self::default();
    }

    fn aim(pos: Pos2, target: Rect, gesture: &mut Gesture, out: &mut Vec<Action>) {
        let unit = ((target.clamp(pos) - target.min) / target.size()).to_pos2();
        gesture.set_cursor(unit);
        let movement = Action::Move {
            x: unit.x.into(),
            y: unit.y.into(),
        };
        if out.last() != Some(&movement) {
            out.push(movement);
        }
    }
}

/// egui-winit mirrors the first finger as a primary pointer. Keep the raw
/// touch gestures but never feed that pointer to the physical mouse path.
///
/// `picture` is the full (possibly zoomed) picture rectangle in screen
/// coordinates and `area` is the viewer surface. Touches may START anywhere
/// in `area` outside HUD controls so a second finger in a portrait letterbox
/// band joins two-finger gestures instead of being dropped.
fn drive(
    events: &[Event],
    gesture: &mut Gesture,
    mouse: &mut Mouse,
    area: Rect,
    picture: Rect,
    holding: bool,
    hud: &Layout,
    blocked: Option<Rect>,
) -> Vec<Action> {
    let outside_hud = |pos: Pos2| {
        !hud.contains(pos) && !blocked.is_some_and(|rect| rect.contains(pos))
    };
    let free_touch = |pos: Pos2| area.contains(pos) && outside_hud(pos);
    let free_mouse = |pos: Pos2| picture.contains(pos) && outside_hud(pos);
    let now = std::time::Instant::now();
    let mut out = Vec::new();
    let mut events = events.iter().peekable();
    while let Some(event) = events.next() {
        match *event {
            Event::Touch { id, phase, pos, .. } => {
                if matches!(phase, TouchPhase::Start | TouchPhase::Move) {
                    events.next_if(|e| matches!(e, Event::PointerMoved(p) if *p == pos));
                }
                if matches!(phase, TouchPhase::Start | TouchPhase::End) {
                    events.next_if(|e| {
                        matches!(e, Event::PointerButton { button: PointerButton::Primary, pressed, .. }
                            if *pressed == (phase == TouchPhase::Start))
                    });
                }
                if matches!(phase, TouchPhase::End | TouchPhase::Cancel) {
                    events.next_if(|e| matches!(e, Event::PointerGone));
                }
                let local = (pos - picture.min).to_pos2();
                match phase {
                    TouchPhase::Start if free_touch(pos) && mouse.held == 0 => {
                        out.extend(gesture.down(id.0, local, picture.size(), now));
                    }
                    TouchPhase::Start => {}
                    TouchPhase::Move => out.extend(gesture.moved(id.0, local, picture.size(), now)),
                    TouchPhase::End => out.extend(gesture.up(id.0, local, picture.size(), now)),
                    TouchPhase::Cancel => out.extend(gesture.cancel(id.0)),
                }
            }
            Event::WindowFocused(false) => {
                mouse.release(&mut out);
                out.extend(gesture.release());
                break;
            }
            Event::PointerMoved(pos) if holding => {
                mouse.at = Some(pos);
                if mouse.held != 0 || (free_mouse(pos) && mouse.local == 0 && !gesture.active()) {
                    Mouse::aim(pos, picture, gesture, &mut out);
                }
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } if holding => {
                mouse.at = Some(pos);
                let button = BUTTONS[button as usize];
                if pressed {
                    if (mouse.held | mouse.local) & button != 0 {
                        continue;
                    }
                    if !free_mouse(pos) || gesture.active() {
                        mouse.local |= button;
                        continue;
                    }
                    mouse.held |= button;
                } else {
                    mouse.local &= !button;
                    if mouse.held & button == 0 {
                        continue;
                    }
                    mouse.held &= !button;
                }
                Mouse::aim(pos, picture, gesture, &mut out);
                out.push(Action::Button {
                    button,
                    down: pressed,
                });
            }
            Event::PointerGone => mouse.release(&mut out),
            Event::MouseWheel { unit, delta, .. }
                if holding && mouse.at.is_some_and(free_mouse) && mouse.local == 0 && !gesture.active() =>
            {
                let units = match unit {
                    egui::MouseWheelUnit::Point => gesture::WHEEL_UNITS_PER_POINT,
                    egui::MouseWheelUnit::Line => 120.0,
                    egui::MouseWheelUnit::Page => picture.height() * gesture::WHEEL_UNITS_PER_POINT,
                };
                let dx = (delta.x * units).round() as i32;
                let dy = (delta.y * units).round() as i32;
                if dx != 0 || dy != 0 {
                    out.push(Action::Wheel { dx, dy });
                }
            }
            _ => {}
        }
    }
    out.extend(gesture.tick(now));
    out
}

/// Per-session state shared with the system back handler.
#[derive(Default)]
pub struct ViewerState {
    sheet: Option<Sheet>,
    mouse: Mouse,
    pub viewport: Viewport,
    screen_key: Option<i32>,
    aspect: f32,
    hint_until: Option<std::time::Instant>,
    hint_shown: bool,
}

impl ViewerState {
    pub fn sync_screen(&mut self, screen_id: Option<i32>) {
        if self.screen_key != screen_id {
            self.screen_key = screen_id;
            self.viewport.reset();
        }
    }

    pub fn trigger_zoom_hint(&mut self) {
        self.hint_shown = true;
        self.hint_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
    }

    fn note_zoom_change(&mut self, was_zoomed: bool) {
        if self.viewport.is_zoomed() && !was_zoomed && !self.hint_shown {
            self.hint_shown = true;
            self.hint_until =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
        }
    }

    pub fn back(&mut self, chrome: &mut super::hud::Hud) -> bool {
        self.mouse = Mouse::default();
        if self.sheet.take().is_some() {
            chrome.show();
            true
        } else if self.viewport.is_zoomed() {
            self.viewport.reset();
            self.hint_until = None;
            chrome.show();
            true
        } else if chrome.visible() {
            chrome.toggle();
            true
        } else {
            false
        }
    }
}

/// Bottom-center pill shown while zoomed; tapping it restores the fitted view.
fn zoom_pill_rect(area: Rect) -> Rect {
    Rect::from_center_size(
        pos2(area.center().x, area.bottom() - 30.0),
        vec2(118.0, 38.0),
    )
}

const KEY_COLUMNS: usize = 5;

/// The sheet's content height, so the layout can keep it on screen: one
/// caption per section, one row per row of chips, and the gaps between.
fn sheet_height(sheet: Sheet, view: &Picture<'_>) -> f32 {
    match sheet {
        Sheet::Operations => {
            let sections = panels::operations(view.control.holding());
            let mut height = 0.0;
            for section in sections {
                height += layout::GAP; // the space after the previous section
                height += layout::CAPTION; // the heading
                height += layout::GAP; // between the heading and the first row
                for _row in section.rows {
                    height += layout::ROW + layout::GAP;
                }
            }
            height
        }
        Sheet::Shortcuts => {
            // A heading, then the four modifiers and eleven keys, five to a row.
            let rows = (keys::MODIFIERS.len() + keys::BAR.len()).div_ceil(KEY_COLUMNS) as f32;
            layout::CAPTION + layout::GAP + rows * (layout::ROW + layout::GAP)
        }
    }
}

/// The viewer's picture, its controls and the sheet they open.
///
/// `tapped` says a tap landed on the picture and the controls should toggle:
/// a viewer who wants a clean picture should not have to wait the countdown
/// out. `gesture` is the fingers on the picture while the token is held.
pub fn picture(
    ui: &mut egui::Ui,
    state: &mut ViewerState,
    view: Picture<'_>,
    action: &mut ViewerAction,
    tapped: &mut bool,
    gesture: Option<&mut Gesture>,
    send: &mut dyn FnMut(&[gesture::Action]),
) {
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, Color32::BLACK);
    if !area.is_positive() {
        return;
    }
    let background = ui.allocate_rect(area, Sense::click());
    let holding = view.control.holding();
    if !view.chrome || (!holding && state.sheet == Some(Sheet::Shortcuts)) {
        state.sheet = None;
    }
    if view.size.x > 0.0 && view.size.y > 0.0 {
        let aspect = view.size.x / view.size.y;
        if state.aspect > 0.0 && (aspect - state.aspect).abs() > 0.03 {
            state.viewport.reset();
        }
        state.aspect = aspect;
    }
    let tools: &[(Icon, &str)] = if view.texture.is_none() {
        state.sheet = None;
        if view.connecting {
            &[(Icon::ArrowLeft, "返回"), (Icon::Collapse, "收起")]
        } else {
            &[
                (Icon::ArrowLeft, "返回"),
                (Icon::Refresh, "重连"),
                (Icon::Collapse, "收起"),
            ]
        }
    } else if holding {
        &[
            (Icon::Sliders, "操作"),
            (Icon::Keyboard, "键盘"),
            (Icon::Shortcuts, "快捷键"),
            (Icon::Collapse, "收起"),
        ]
    } else {
        &[(Icon::Sliders, "操作"), (Icon::Collapse, "收起")]
    };
    let count = if view.chrome { tools.len() } else { 0 };
    let height = state.sheet.map_or(0.0, |sheet| sheet_height(sheet, &view));
    let mut hud = Layout::new(layout::Input {
        area,
        size: view.size,
        chrome: view.chrome,
        tools: count,
        sheet: state.sheet,
        sheet_height: height,
    });
    let texture = view
        .texture
        .filter(|_| view.size.x > 0.0 && view.size.y > 0.0);
    let mut gesture = gesture;
    if view.chrome {
        hud.readout = readout(ui, &hud, &view, false);
    }

    if !holding {
        state.mouse = Mouse::default();
    }
    let mut touch_acted = false;
    let mut pill_rect = None;
    if state.viewport.is_zoomed() && texture.is_some() && gesture.is_some() {
        pill_rect = Some(zoom_pill_rect(area));
    }
    if let Some(g) = gesture.as_deref_mut() {
        g.set_holding(holding);
        g.set_zoomed(state.viewport.is_zoomed());
        g.set_gesture_options(view.smart_gestures, view.two_finger_right, view.haptics);
        let focused = ui.input(|i| i.focused);
        let opened_now = state.sheet;
        let can_drive = texture.is_some()
            && focused
            && opened_now.is_none()
            && state.sheet.is_none();
        let pre_full = state.viewport.full_rect(area, view.size);
        let cursor_before = g.cursor();
        let out = if can_drive {
            ui.input(|i| drive(&i.events, g, &mut state.mouse, area, pre_full, holding, &hud, pill_rect))
        } else {
            let mut out = g.release();
            state.mouse.release(&mut out);
            out
        };
        let was_zoomed = state.viewport.is_zoomed();
        let ops = g.take_local();
        let had_local = !ops.is_empty();
        for op in ops {
            match op {
                gesture::LocalEvent::Pinch { from, to, factor } => state.viewport.pinch(
                    pre_full.min + from.to_vec2(),
                    pre_full.min + to.to_vec2(),
                    factor,
                    area,
                    view.size,
                ),
                gesture::LocalEvent::Pan { delta } => state.viewport.pan_by(delta, area, view.size),
                gesture::LocalEvent::SmartZoom { pivot } => state.viewport.smart_zoom(
                    pre_full.min + pivot.to_vec2(),
                    area,
                    view.size,
                ),
            }
        }
        // Follow the trackpad cursor when the cursor itself moved (or while
        // pinch-zooming around it), but never yank a double-tap smart zoom
        // back away from the spot the user just aimed at.
        if holding
            && view.control.mode == gesture::Mode::Trackpad
            && state.viewport.is_zoomed()
            && (cursor_before != g.cursor() || had_local)
        {
            state.viewport.keep_in_view(g.cursor(), area, view.size);
        }
        state.note_zoom_change(was_zoomed);
        for h in g.take_haptics() {
            action.haptic_events.push(h);
        }
        if had_local {
            ui.ctx().request_repaint();
        }
        let now = std::time::Instant::now();
        if let Some(delay) = g.next_repaint_in(now) {
            ui.ctx().request_repaint_after(delay);
        }
        touch_acted = g.acted() || g.multi_touched() || (holding && !out.is_empty());
        if holding && !out.is_empty() {
            send(&out);
        }
    }

    let full_rect = state.viewport.full_rect(area, view.size);
    if let Some(texture) = texture {
        if let Some((vis, uv)) = state.viewport.draw_quad(area, view.size) {
            ui.painter().image(texture.id(), vis, uv, Color32::WHITE);
        }
        let cursor_at = gesture
            .as_deref()
            .map(|g| g.cursor())
            .or(view.cursor);
        if view.cursor.is_some() {
            if let Some(at) = cursor_at {
                draw_cursor(ui, full_rect, at);
            }
        }
    } else {
        let message = if !view.status.is_empty() {
            view.status
        } else if view.connecting {
            "正在连接…"
        } else {
            "等待远端画面…"
        };
        let galley = ui.painter().layout(
            message.to_owned(),
            FontId::proportional(theme::BODY),
            TEXT,
            area.width() * 0.7,
        );
        let origin = area.center() - galley.size() * 0.5;
        ui.painter().galley(origin, galley, TEXT);
        if view.connecting {
            let rect =
                Rect::from_center_size(pos2(area.center().x, origin.y - 24.0), Vec2::splat(26.0));
            ui.put(rect, egui::Spinner::new().color(theme::ACCENT));
        }
    }
    let opened = state.sheet;
    if view.chrome {
        hud.readout = readout(ui, &hud, &view, true);
        if let Some(bar) = hud.bar {
            bar_tools(ui, bar, hud.back, &view, action);
            if action.close && opened.is_some() {
                state.sheet = None;
                action.close = false;
            }
        }
        if let (Some(pane), Some(kind)) = (hud.sheet, opened) {
            match kind {
                Sheet::Operations => operations_sheet(ui, pane, &view, action),
                Sheet::Shortcuts => shortcuts(ui, pane, &view, action),
            }
        }
        if let Some(rail) = hud.rail {
            edge(ui, rail);
        }
        for (index, &(icon, label)) in tools.iter().enumerate() {
            let kind = match icon {
                Icon::Sliders => Some(Sheet::Operations),
                Icon::Shortcuts => Some(Sheet::Shortcuts),
                _ => None,
            };
            let selected = kind.is_some() && kind == opened;
            let marked = (icon == Icon::Sliders && holding)
                || (icon == Icon::Shortcuts && !view.latched.is_empty());
            if tool(ui, hud.tool(index, count), icon, label, selected, marked) {
                state.sheet = if selected { None } else { kind };
                match icon {
                    Icon::ArrowLeft => action.close = true,
                    Icon::Refresh => action.reconnect = true,
                    Icon::Keyboard => action.keyboard = true,
                    Icon::Collapse => *tapped = true,
                    _ => {}
                }
            }
        }
    } else {
        if let Some(handle) = hud.handle {
            edge(ui, handle);
            if tool(ui, handle, Icon::Expand, "展开工具", false, false) {
                *tapped = true;
            }
        }
    }

    if let Some(preset) = action.zoom_preset.take() {
        let was_zoomed = state.viewport.is_zoomed();
        let anchor = match (&gesture, view.control.mode) {
            (Some(g), gesture::Mode::Trackpad) => state.viewport.to_screen(g.cursor(), area, view.size),
            _ => area.center(),
        };
        state.viewport.set_zoom(preset.factor(), anchor, area, view.size);
        state.note_zoom_change(was_zoomed);
        state.sheet = None;
        ui.ctx().request_repaint();
    }

    if background.clicked()
        && let Some(pos) = background.interact_pointer_pos()
        && !hud.contains(pos)
        && !pill_rect.is_some_and(|r| r.contains(pos))
        && !touch_acted
    {
        if opened.is_some() {
            state.sheet = None;
        } else if !holding || !hud.target.contains(pos) || texture.is_none() {
            *tapped = true;
        }
    }
    let interrupt = action.close || action.reconnect || action.settings || action.keyboard;
    if interrupt {
        if let Some(g) = gesture.as_deref_mut() {
            let mut rel = g.release();
            state.mouse.release(&mut rel);
            if holding && !rel.is_empty() {
                send(&rel);
            }
        }
    }
    if interrupt || *tapped {
        state.sheet = None;
    }
    action.interacting = opened.is_some()
        || state.sheet.is_some()
        || gesture.as_deref().is_some_and(|g| g.active())
        || ui.input(|i| {
            i.pointer.press_origin().is_some_and(|p| hud.contains(p))
                || (i.pointer.any_released()
                    && i.pointer.interact_pos().is_some_and(|p| hud.contains(p)))
        });
    if opened != state.sheet || *tapped {
        ui.ctx().request_repaint();
    }

    if state.viewport.is_zoomed() && texture.is_some() && gesture.is_some() {
        let pill = pill_rect.unwrap_or_else(|| zoom_pill_rect(area));
        let response = ui.interact(pill, ui.id().with("viewer-zoom-reset"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "还原缩放")
        });
        ui.painter().rect(
            pill,
            18,
            Color32::from_black_alpha(218),
            Stroke::new(1.0, theme::ACCENT),
            StrokeKind::Inside,
        );
        ui.painter().text(
            pill.center(),
            Align2::CENTER_CENTER,
            format!("{:.1}× 还原", state.viewport.zoom),
            FontId::proportional(SMALL),
            ACCENT_LIGHT,
        );
        if response.clicked() {
            state.viewport.reset();
            if let Some(g) = gesture.as_deref_mut() {
                let _ = g.release();
            }
            state.mouse = Mouse::default();
            state.hint_until = None;
            action.interacting = true;
            ui.ctx().request_repaint();
        }
        if let Some(until) = state.hint_until {
            let now = std::time::Instant::now();
            if now < until && state.sheet.is_none() {
                let text = if view.control.mode == gesture::Mode::Trackpad {
                    "以光标为中心缩放 · 视野自动跟随光标 · 双指双击还原"
                } else {
                    "单指拨动画面 · 双指滑滚轮 · 双指双击还原"
                };
                let mut job = egui::text::LayoutJob::simple_singleline(
                    text.to_owned(),
                    FontId::proportional(TINY),
                    TEXT,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width((area.width() - 32.0).max(40.0));
                let galley = ui.painter().layout_job(job);
                let gpos = pos2(
                    area.center().x - galley.size().x * 0.5,
                    pill.top() - galley.size().y - 10.0,
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(gpos - vec2(8.0, 4.0), galley.size() + vec2(16.0, 8.0)),
                    8,
                    Color32::from_black_alpha(195),
                );
                ui.painter().galley(gpos, galley, TEXT);
                ui.ctx().request_repaint_after(until.saturating_duration_since(now));
            } else if now >= until {
                state.hint_until = None;
            }
        }
    }
}
/// The arrow drawn for the 触控板 pointer, in the pointer's own units: the
/// tip is the click point, and the shaft joins the arrowhead's lower edge.
const ARROW: [Vec2; 7] = [
    Vec2::new(0.0, 0.0),
    Vec2::new(0.0, 14.6),
    Vec2::new(3.9, 13.2),
    Vec2::new(6.2, 19.1),
    Vec2::new(9.2, 18.0),
    Vec2::new(6.9, 12.1),
    Vec2::new(11.2, 10.6),
];

/// The trackpad pointer: an ordinary mouse arrow whose tip sits on the host's
/// cursor position, so it reads the same way as the cursor drawn into the
/// picture. The host still draws the real cursor into the stream; this one
/// stands in for a finger that cannot see it.
fn draw_cursor(ui: &mut egui::Ui, target: Rect, at: egui::Pos2) {
    let tip = pos2(
        target.left() + at.x * target.width(),
        target.top() + at.y * target.height(),
    );
    let scale = 1.0;
    let points = |offset: Vec2| -> Vec<Pos2> {
        ARROW
            .iter()
            .map(|point| tip + *point * scale + offset)
            .collect()
    };
    let fill = |points: &[Pos2], color: Color32| -> egui::Mesh {
        let mut mesh = egui::Mesh::default();
        for point in points {
            mesh.colored_vertex(*point, color);
        }
        // The arrowhead, then the shaft where its corners meet the head's
        // lower edge. The mesh has no seams inside the fill; the outline below
        // covers the outside.
        for [a, b, c] in [[0, 1, 6], [2, 3, 4], [2, 4, 5]] {
            mesh.add_triangle(a, b, c);
        }
        mesh
    };
    let arrow = points(Vec2::ZERO);
    let painter = ui.painter();
    painter.add(egui::Shape::mesh(fill(
        &points(vec2(1.0, 1.5)),
        Color32::from_black_alpha(70),
    )));
    painter.add(egui::Shape::mesh(fill(&arrow, Color32::WHITE)));
    painter.add(egui::Shape::closed_line(
        arrow,
        Stroke::new(1.05, Color32::from_black_alpha(220)),
    ));
}

const OUTLINE: Stroke = Stroke {
    width: 0.8,
    color: Color32::from_rgb(66, 79, 98),
};
const WASH: Color32 = Color32::from_rgb(19, 25, 35);

fn edge(ui: &egui::Ui, rect: Rect) {
    let corners = CornerRadius {
        nw: 13,
        sw: 13,
        ne: 0,
        se: 0,
    };
    ui.painter()
        .rect(rect, corners, WASH, OUTLINE, StrokeKind::Inside);
}

fn tool(ui: &egui::Ui, rect: Rect, icon: Icon, label: &str, selected: bool, marked: bool) -> bool {
    let response = ui.interact(rect, ui.id().with(("tool", label)), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
    });
    let p = ui.painter();
    if selected || response.hovered() || response.is_pointer_button_down_on() {
        p.rect_filled(
            rect.shrink(3.0),
            9,
            if selected {
                theme::SELECTION
            } else {
                theme::HOVER
            },
        );
    }
    let color = if selected || icon == Icon::Expand {
        ACCENT_LIGHT
    } else {
        TEXT
    };
    let caption = rect.height() >= 40.0 && icon != Icon::Expand;
    let center = if caption {
        rect.center() - vec2(0.0, 7.0)
    } else {
        rect.center()
    };
    let size = (rect.height() - 3.0).clamp(1.0, 20.0);
    paint_icon(
        p,
        Rect::from_center_size(center, Vec2::splat(size)),
        icon,
        color,
    );
    if marked {
        p.circle_filled(center + vec2(12.0, -7.0), 2.6, theme::GREEN);
    }
    if caption {
        p.text(
            rect.center() + vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            color,
        );
    }
    response.clicked()
}

/// The bar above the picture, when the screen has a band for one: the way
/// out, what this stream is, and what the host has granted. It is where a
/// console puts them, and it is the one place a tap cannot reach the desktop.
fn bar_tools(
    ui: &mut egui::Ui,
    bar: Rect,
    back: Option<Rect>,
    view: &Picture<'_>,
    action: &mut ViewerAction,
) {
    let p = ui.painter();
    p.rect(
        bar,
        CornerRadius {
            sw: 0,
            se: 0,
            ..Default::default()
        },
        WASH,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    if let Some(rect) = back {
        let response = ui.interact(rect, ui.id().with("viewer-back"), Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "返回"));
        let tint = if response.hovered() {
            ACCENT_LIGHT
        } else {
            TEXT
        };
        paint_icon(
            p,
            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
            Icon::ArrowLeft,
            tint,
        );
        if response.clicked() {
            action.close = true;
        }
    }
    let left = back.map_or(bar.left() + 12.0, |rect| rect.right() + 4.0);
    let mut right = bar.right() - 12.0;
    // The control word goes on the right, in the colour of what it means.
    let word = view.control.word();
    let color = if view.control.holding() {
        theme::GREEN
    } else if view.control.state == ControlState::Asking {
        theme::AMBER
    } else {
        ACCENT_LIGHT
    };
    let note = p.text(
        pos2(right, bar.center().y),
        Align2::RIGHT_CENTER,
        word,
        FontId::proportional(SMALL),
        color,
    );
    right = note.left() - layout::GAP;
    // Then the host's ceiling, when it is not obvious from the summary.
    if !view.limit.is_empty() {
        let note = p.text(
            pos2(right, bar.center().y),
            Align2::RIGHT_CENTER,
            view.limit,
            FontId::proportional(TINY),
            MUTED,
        );
        right = note.left() - layout::GAP;
    }
    let title = if view.alias.is_empty() {
        "远端画面"
    } else {
        &view.alias
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        FontId::proportional(SMALL),
        TEXT,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(1.0));
    let galley = p.layout_job(job);
    p.galley(
        pos2(left, bar.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );
}

/// The connection's own numbers, drawn over the picture the way a console
/// draws them: small, monospaced, in a corner, and out of the way. They are
/// not a control, so they sit in the one place a finger does not reach for —
/// and a tap on them still must not fall through to the desktop.
fn readout(ui: &egui::Ui, hud: &Layout, view: &Picture<'_>, paint: bool) -> Option<Rect> {
    let mut lines = view
        .stats
        .lines()
        .enumerate()
        .map(|(i, text)| (text, if i == 0 { theme::GREEN } else { TEXT }))
        .collect::<Vec<_>>();
    if let Some(reason) = view.control.blocked() {
        lines.push((reason, theme::AMBER));
    }
    if !view.error.is_empty() {
        lines.push((view.error, theme::RED));
    }
    if lines.is_empty() {
        return None;
    }
    let p = ui.painter();
    let width = (hud.area.width() - layout::RAIL - 20.0).clamp(1.0, 226.0);
    let galleys: Vec<_> = lines
        .into_iter()
        .map(|(text, color)| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                FontId::monospace(10.5),
                color,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            p.layout_job(job)
        })
        .collect();
    let mut size = Vec2::ZERO;
    for line in &galleys {
        size.x = size.x.max(line.size().x);
        size.y += line.size().y;
    }
    let padding = vec2(6.0, 5.0);
    // Under the bar when there is one: the bar already owns the top edge.
    let top = hud.bar.map_or(hud.area.top(), |bar| bar.bottom()) + padding.y;
    let rect = Rect::from_min_size(pos2(hud.area.left(), top), size + padding * 2.0);
    let rect = rect.intersect(hud.area);
    if rect.width() < size.x || rect.height() < size.y {
        return None;
    }
    if hud.sheet.is_some_and(|pane| pane.intersects(rect)) {
        return None;
    }
    if !paint {
        return Some(rect);
    }
    if rect.intersects(hud.target) {
        p.rect_filled(
            rect,
            CornerRadius {
                se: 9,
                ..Default::default()
            },
            Color32::from_black_alpha(202),
        );
    }
    let mut pos = rect.min + padding;
    for line in galleys {
        let height = line.size().y;
        p.galley(pos, line, TEXT);
        pos.y += height;
    }
    Some(rect)
}

/// One section of the operations sheet: its heading, the readout beside it,
/// and the rows of chips underneath.
fn section(ui: &mut egui::Ui, section: &Section, view: &Picture<'_>, action: &mut ViewerAction) {
    let note = match section.readout {
        panels::Readout::None => String::new(),
        panels::Readout::Zoom => format!("{:.1}×", view.zoom),
        panels::Readout::Control => view.control.word().to_owned(),
        panels::Readout::Stream => {
            if view.limit.is_empty() {
                view.summary.to_owned()
            } else {
                format!("{} · {}", view.summary, view.limit)
            }
        }
    };
    let color = match section.readout {
        panels::Readout::Control if view.control.holding() => theme::GREEN,
        panels::Readout::Control if view.control.state == ControlState::Asking => theme::AMBER,
        panels::Readout::Control => ACCENT_LIGHT,
        panels::Readout::Zoom => ACCENT_LIGHT,
        _ => MUTED,
    };
    caption(ui, section.title, &note, color);
    for row in section.rows {
        let slots = row.entries;
        for (slot, rect) in slots.iter().zip(row_rects(ui, slots.len())) {
            let picked = picked(*slot, view);
            let is_toggle = matches!(
                slot,
                Slot::SmartGestures | Slot::TwoFingerRight | Slot::Haptics
            );
            let color = if *slot == Slot::Close {
                theme::RED
            } else {
                TEXT
            };
            if !chip(ui, rect, slot.label(), picked, color) || (picked && !is_toggle) {
                continue;
            }
            match *slot {
                Slot::Mode(_) => action.toggle_mode = true,
                Slot::Zoom(preset) => action.zoom_preset = Some(preset),
                Slot::SmartGestures => action.toggle_smart_gestures = true,
                Slot::TwoFingerRight => action.toggle_two_finger_right = true,
                Slot::Haptics => action.toggle_haptics = true,
                Slot::Typing(typing) => action.typing = Some(typing),
                Slot::Settings => action.settings = true,
                Slot::Reconnect => action.reconnect = true,
                Slot::Quality(tier) => action.quality = Some(tier),
                Slot::Audio => action.audio = true,
                Slot::Screens => action.screens = true,
                Slot::Cameras => action.cameras = true,
                Slot::DisplayTools => action.display_tools = true,
                Slot::Annotate => action.annotate = true,
                Slot::Files => action.files = true,
                Slot::Close => action.close = true,
            }
        }
    }
    ui.add_space(layout::GAP);
}

/// Whether a chip is the choice in force.
fn picked(slot: Slot, view: &Picture<'_>) -> bool {
    match slot {
        Slot::Mode(mode) => view.control.mode == mode,
        Slot::Typing(typing) => view.typing == typing,
        Slot::Quality(tier) => view.held == tier,
        Slot::Zoom(preset) => preset.matches(view.zoom),
        Slot::SmartGestures => view.smart_gestures,
        Slot::TwoFingerRight => view.two_finger_right,
        Slot::Haptics => view.haptics,
        _ => false,
    }
}

fn operations_sheet(ui: &mut egui::Ui, rect: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    let sections = panels::operations(view.control.holding());
    sheet(ui, rect, "operations", |ui| {
        for piece in sections {
            section(ui, piece, view, action);
        }
    });
}

/// The shortcut keys: the four modifiers that latch, and the keys a phone has
/// no other way to send.
fn shortcuts(ui: &mut egui::Ui, rect: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    sheet(ui, rect, "shortcuts", |ui| shortcut_rows(ui, view, action));
}

fn shortcut_rows(ui: &mut egui::Ui, view: &Picture<'_>, action: &mut ViewerAction) {
    caption(ui, "快捷键", "点亮修饰键以组合", MUTED);
    let mut keys = keys::MODIFIERS
        .iter()
        .chain(keys::BAR)
        .enumerate()
        .peekable();
    while keys.peek().is_some() {
        let rects = row_rects(ui, KEY_COLUMNS);
        for (rect, (index, key)) in rects.zip(&mut keys) {
            let modifier = index < keys::MODIFIERS.len();
            let picked = modifier && view.latched.contains(&key.usage);
            if chip(
                ui,
                rect,
                key.label,
                picked,
                if modifier { ACCENT_LIGHT } else { TEXT },
            ) {
                if modifier {
                    action.toggle_modifier = Some(key.usage);
                } else {
                    action.key = Some(key.usage);
                }
            }
        }
    }
}

/// The sheet's chrome, and the scroll area its sections live in. Rows are
/// fixed touch targets; only a genuinely short window (for example with the
/// keyboard up) scrolls, and clipping is also the hit-test boundary.
fn sheet(ui: &mut egui::Ui, rect: Rect, salt: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.painter().rect(
        rect,
        14,
        Color32::from_rgba_unmultiplied(19, 25, 35, 248),
        OUTLINE,
        StrokeKind::Inside,
    );
    let inner = rect.shrink(layout::PAD);
    if !inner.is_positive() {
        return;
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(inner);
    child.spacing_mut().item_spacing = Vec2::splat(layout::GAP);
    egui::ScrollArea::vertical()
        .id_salt(("viewer-sheet", salt))
        .auto_shrink([false, true])
        .show(&mut child, body);
}

/// Allocate one row and split it into equal touch targets.
fn row_rects(ui: &mut egui::Ui, count: usize) -> impl Iterator<Item = Rect> + use<> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), layout::ROW), Sense::hover());
    let stride = (rect.width() + layout::GAP) / count.max(1) as f32;
    let size = vec2((stride - layout::GAP).max(1.0), layout::ROW);
    (0..count).map(move |i| Rect::from_min_size(rect.min + vec2(i as f32 * stride, 0.0), size))
}

fn caption(ui: &mut egui::Ui, title: &str, note: &str, color: Color32) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), layout::CAPTION), Sense::hover());
    let p = ui.painter();
    let note = p.text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        note,
        FontId::proportional(TINY),
        color,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        FontId::proportional(SMALL),
        TEXT,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (note.left() - rect.left() - layout::GAP).max(1.0),
    );
    let galley = p.layout_job(job);
    p.galley(
        rect.left_center() - vec2(0.0, galley.size().y * 0.5),
        galley,
        TEXT,
    );
}

fn chip(ui: &egui::Ui, rect: Rect, text: &str, picked: bool, color: Color32) -> bool {
    let response = ui.interact(rect, ui.id().with(("chip", text)), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, picked, text));
    let fill = if picked || response.is_pointer_button_down_on() {
        theme::SELECTION
    } else if response.hovered() {
        theme::HOVER
    } else {
        Color32::from_rgb(36, 45, 58)
    };
    ui.painter().rect_filled(rect, 8, fill);
    if picked {
        ui.painter()
            .rect_stroke(rect, 8, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(SMALL),
        if picked { ACCENT_LIGHT } else { color },
    );
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_drive(
        events: &[Event],
        gesture: &mut Gesture,
        mouse: &mut Mouse,
        target: Rect,
        hud: &Layout,
    ) -> Vec<Action> {
        super::drive(events, gesture, mouse, hud.area, target, true, hud, None)
    }
    use crate::ui::layout::Style;

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height))
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn wheel(x: f32, y: f32) -> Event {
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(x, y),
            phase: TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_physical_mouse_uses_absolute_coordinates_even_in_trackpad_mode() {
        let mut gesture = Gesture::default();
        gesture.set_mode(gesture::Mode::Trackpad);
        let screen = area(800.0, 360.0);
        let target = layout::picture_rect(screen, vec2(640.0, 360.0));
        let hud = Layout::new(layout::Input {
            area: screen,
            size: vec2(640.0, 360.0),
            chrome: false,
            tools: 0,
            sheet: None,
            sheet_height: 0.0,
        });
        let mut mouse = Mouse::default();
        let at = pos2(240.0, 180.0);
        let moved = Action::Move { x: 0.25, y: 0.5 };
        assert_eq!(
            run_drive(
                &[Event::PointerMoved(at)],
                &mut gesture,
                &mut mouse,
                target,
                &hud
            ),
            [moved]
        );
        assert_eq!(gesture.cursor(), pos2(0.25, 0.5));
        assert_eq!(
            run_drive(&[wheel(0.5, -1.0)], &mut gesture, &mut mouse, target, &hud),
            [Action::Wheel { dx: 60, dy: -120 }]
        );
        for (key, mask) in [
            (PointerButton::Primary, 1),
            (PointerButton::Secondary, 2),
            (PointerButton::Middle, 16),
            (PointerButton::Extra1, 32),
            (PointerButton::Extra2, 64),
        ] {
            assert_eq!(
                run_drive(
                    &[button(at, key, true)],
                    &mut gesture,
                    &mut mouse,
                    target,
                    &hud
                ),
                [
                    moved,
                    Action::Button {
                        button: mask,
                        down: true
                    }
                ]
            );
            let outside = pos2(799.0, 180.0);
            assert_eq!(
                run_drive(
                    &[Event::PointerMoved(outside), button(outside, key, false)],
                    &mut gesture,
                    &mut mouse,
                    target,
                    &hud
                ),
                [
                    Action::Move { x: 1.0, y: 0.5 },
                    Action::Button {
                        button: mask,
                        down: false
                    }
                ]
            );
            assert_eq!(mouse.held, 0);
        }
    }

    #[test]
    fn local_clicks_and_wheels_do_not_leak_and_lost_capture_releases_buttons() {
        let mut gesture = Gesture::default();
        let mut mouse = Mouse::default();
        let target = area(640.0, 360.0);
        let hud = Layout::new(layout::Input {
            area: target,
            size: target.size(),
            chrome: true,
            tools: 4,
            sheet: Some(Sheet::Shortcuts),
            sheet_height: 300.0,
        });
        let local = hud.sheet.expect("sheet").center();
        let remote = pos2(120.0, 120.0);
        let key = PointerButton::Primary;
        let local_drag = [
            Event::PointerMoved(local),
            wheel(1.0, 1.0),
            button(local, key, true),
            Event::PointerMoved(remote),
            button(remote, key, false),
        ];
        assert!(run_drive(&local_drag, &mut gesture, &mut mouse, target, &hud).is_empty());
        for lost in [Event::PointerGone, Event::WindowFocused(false)] {
            run_drive(
                &[
                    button(remote, key, true),
                    button(remote, PointerButton::Middle, true),
                ],
                &mut gesture,
                &mut mouse,
                target,
                &hud,
            );
            assert_eq!(
                run_drive(
                    &[lost, wheel(0.0, 2.0)],
                    &mut gesture,
                    &mut mouse,
                    target,
                    &hud
                ),
                [
                    Action::Button {
                        button: 1,
                        down: false
                    },
                    Action::Button {
                        button: 16,
                        down: false
                    }
                ]
            );
        }
    }

    #[test]
    fn touch_emulation_does_not_duplicate_a_tap_or_turn_a_hud_press_into_a_click() {
        let target = area(640.0, 360.0);
        let hud = Layout::new(layout::Input {
            area: target,
            size: target.size(),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 0.0,
        });
        let mut gesture = Gesture::default();
        let mut mouse = Mouse::default();
        let tap = |pos| {
            let touch = |phase| Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(1),
                phase,
                pos,
                force: None,
            };
            [
                touch(TouchPhase::Start),
                Event::PointerMoved(pos),
                button(pos, PointerButton::Primary, true),
                touch(TouchPhase::End),
                button(pos, PointerButton::Primary, false),
                Event::PointerGone,
            ]
        };
        let rail = hud.rail.expect("rail");
        assert!(run_drive(&tap(rail.center()), &mut gesture, &mut mouse, target, &hud).is_empty());
        let out = run_drive(
            &tap(target.center()),
            &mut gesture,
            &mut mouse,
            target,
            &hud,
        );
        assert_eq!(out.len(), 4);
        assert_eq!(
            out[2],
            Action::Button {
                button: 1,
                down: true
            }
        );
        assert_eq!(
            out[3],
            Action::Button {
                button: 1,
                down: false
            }
        );
    }

    fn viewer(control: Control) -> Picture<'static> {
        Picture {
            texture: None,
            size: vec2(1920.0, 1080.0),
            connecting: false,
            status: "",
            stats: "P2P · UDP",
            summary: "超清 · 60 FPS",
            limit: "上限 原画",
            held: Tier::High,
            typing: Typing::Direct,
            error: "",
            chrome: true,
            alias: "Workstation".to_owned(),
            control,
            cursor: None,
            zoom: 1.0,
            smart_gestures: true,
            two_finger_right: true,
            haptics: false,
            latched: &[],
        }
    }

    /// Draw the viewer the same way the app does. Keep state between frames so
    /// both the touch and its synthesized pointer events reach the real controls.
    struct Harness {
        ctx: egui::Context,
        texture: egui::TextureHandle,
        screen: Rect,
        state: ViewerState,
        gesture: Gesture,
        control: Control,
        sent: Vec<Action>,
        toggles: usize,
    }

    impl Harness {
        fn new(screen: Rect, holding: bool) -> Self {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let texture = ctx.load_texture(
                "desktop",
                egui::ColorImage::filled([16, 9], Color32::GRAY),
                Default::default(),
            );
            let mut frame = Self {
                ctx,
                texture,
                screen,
                state: ViewerState::default(),
                gesture: Gesture::default(),
                control: Control {
                    state: if holding {
                        ControlState::Holding
                    } else {
                        ControlState::Viewing
                    },
                    ..Default::default()
                },
                sent: vec![],
                toggles: 0,
            };
            frame.tick(vec![]);
            frame
        }

        fn tick(&mut self, events: Vec<Event>) -> ViewerAction {
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                focused: true,
                ..Default::default()
            };
            let mut action = ViewerAction::default();
            let mut tapped = false;
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut view = viewer(self.control.clone());
                view.texture = Some(&self.texture);
                picture(
                    ui,
                    &mut self.state,
                    view,
                    &mut action,
                    &mut tapped,
                    Some(&mut self.gesture),
                    &mut |events| self.sent.extend_from_slice(events),
                );
            });
            output.textures_delta.clear();
            self.toggles += usize::from(tapped);
            action
        }

        fn tap(&mut self, pos: Pos2) -> ViewerAction {
            let touch = |phase| Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(1),
                phase,
                pos,
                force: None,
            };
            self.tick(vec![
                touch(TouchPhase::Start),
                Event::PointerMoved(pos),
                button(pos, PointerButton::Primary, true),
            ]);
            let action = self.tick(vec![
                touch(TouchPhase::End),
                button(pos, PointerButton::Primary, false),
                Event::PointerGone,
            ]);
            self.tick(vec![]);
            action
        }

        fn tap_tool(&mut self, index: usize) {
            let tools = if self.control.holding() { 4 } else { 2 };
            let layout = Layout::new(layout::Input {
                area: self.screen,
                size: vec2(1920., 1080.),
                chrome: true,
                tools,
                sheet: None,
                sheet_height: 0.0,
            });
            self.tap(layout.tool(index, tools).center());
        }
    }

    #[test]
    fn visible_rail_and_readout_leave_the_picture_interactive() {
        for screen in [
            area(411., 891.),
            area(891., 411.),
            area(360., 720.),
            area(640., 360.),
            area(320., 640.),
        ] {
            let mut control = Harness::new(screen, true);
            control.tap(screen.center());
            assert_eq!(
                control
                    .sent
                    .iter()
                    .filter(|a| matches!(a, Action::Button { down: true, .. }))
                    .count(),
                1,
                "{screen:?}"
            );
            assert_eq!(
                control
                    .sent
                    .iter()
                    .filter(|a| matches!(a, Action::Button { down: false, .. }))
                    .count(),
                1
            );
            assert_eq!(control.toggles, 0);
            let mut watch = Harness::new(screen, false);
            watch.tap(screen.center());
            assert!(watch.sent.is_empty());
            assert_eq!(watch.toggles, 1, "{screen:?}");
        }
    }

    #[test]
    fn tapping_outside_the_sheet_only_dismisses_it() {
        for screen in [area(411., 891.), area(891., 411.)] {
            for holding in [true, false] {
                let mut viewer = Harness::new(screen, holding);
                viewer.tap_tool(0);
                assert_eq!(viewer.state.sheet, Some(Sheet::Operations));
                let outside = pos2(
                    if screen.width() > 500. { 155. } else { 35. },
                    screen.center().y,
                );
                let action = viewer.tap(outside);
                assert_eq!(viewer.state.sheet, None);
                assert!(!action.close);
                assert_eq!(viewer.toggles, 0);
                assert!(viewer.sent.is_empty());
            }
        }
    }

    #[test]
    fn edge_shortcut_tool_opens_all_rows_and_last_key_works() {
        let screen = area(640., 360.);
        let mut app = Harness::new(screen, true);
        app.tap_tool(2);
        assert_eq!(app.state.sheet, Some(Sheet::Shortcuts));
        let h = sheet_height(Sheet::Shortcuts, &viewer(app.control.clone()));
        let pane = Layout::new(layout::Input {
            area: screen,
            size: vec2(1920., 1080.),
            chrome: true,
            tools: 4,
            sheet: Some(Sheet::Shortcuts),
            sheet_height: h,
        })
        .sheet
        .unwrap();
        let inner = pane.shrink(layout::PAD);
        let action = app.tap(inner.right_bottom() - vec2(20., layout::GAP + layout::ROW / 2.));
        assert_eq!(action.key, Some(keys::usage::CONTEXT_MENU));
        assert!(app.sent.is_empty());
        app.control.state = ControlState::Viewing;
        app.tick(vec![]);
        assert!(app.state.sheet.is_none());
    }

    #[test]
    fn back_dismisses_one_layer_at_a_time() {
        for sheet in [Sheet::Operations, Sheet::Shortcuts] {
            let mut hud = super::super::hud::Hud::showing();
            let mut state = ViewerState {
                sheet: Some(sheet),
                mouse: Mouse {
                    at: Some(pos2(10., 10.)),
                    held: gesture::LEFT,
                    local: gesture::RIGHT,
                },
                ..Default::default()
            };
            assert!(state.back(&mut hud));
            assert!(state.sheet.is_none() && hud.visible());
            assert_eq!(state.mouse.held, 0);
            assert_eq!(state.mouse.local, 0);
            assert!(state.mouse.at.is_none());
            assert!(state.back(&mut hud));
            assert!(!hud.visible());
            assert!(!state.back(&mut hud));
        }
    }

    /// A picture that fills the viewer leaves the tools on its edge, and a
    /// finger that starts on a tool never reaches the remote desktop.
    #[test]
    fn the_tools_sit_off_the_desktop_in_both_shapes() {
        for screen in [area(891.0, 411.0), area(411.0, 891.0)] {
            let layout = Layout::new(layout::Input {
                area: screen,
                size: vec2(1920.0, 1080.0),
                chrome: true,
                tools: 4,
                sheet: None,
                sheet_height: 0.0,
            });
            let style = Style::of(screen);
            assert_eq!(layout.style, style);
            assert!(layout.rail.is_some());
            assert!(!layout.covers(layout.target), "{layout:?}");
        }
    }

    /// The sheet's height is what its content actually takes, to the last
    /// point: a pane sized short would put the last row of chips under the
    /// fold, and one sized long wastes the picture it covers.
    #[test]
    fn the_sheet_is_as_tall_as_its_chips() {
        for holding in [false, true] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let view = viewer(Control {
                state: if holding {
                    ControlState::Holding
                } else {
                    ControlState::Viewing
                },
                ..Default::default()
            });
            for sheet in [Sheet::Operations, Sheet::Shortcuts] {
                if sheet == Sheet::Shortcuts && !holding {
                    continue;
                }
                let measured = measure_sheet(&ctx, sheet, &view, holding);
                let wanted = sheet_height(sheet, &view);
                assert!(
                    (measured - wanted).abs() <= 0.5,
                    "{sheet:?} holding={holding}: the content is {measured} pt, the sheet {wanted} pt"
                );
            }
        }
    }

    /// Lays a sheet's body out at the pane's own width and spacing, and says
    /// how tall it came out.
    fn measure_sheet(ctx: &egui::Context, sheet: Sheet, view: &Picture<'_>, holding: bool) -> f32 {
        let width = layout::SHEET_MAX - 2.0 * layout::PAD;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 4000.0))),
            ..Default::default()
        };
        let mut measured = f32::NAN;
        // Two passes: the fonts come back on the first, the sizes on the second.
        for _ in 0..2 {
            let mut action = ViewerAction::default();
            let mut frame = ctx.run_ui(input.clone(), |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(layout::GAP);
                let before = ui.cursor().top();
                match sheet {
                    Sheet::Operations => {
                        for piece in panels::operations(holding) {
                            section(ui, piece, view, &mut action);
                        }
                    }
                    Sheet::Shortcuts => shortcut_rows(ui, view, &mut action),
                }
                measured = ui.cursor().top() - before;
            });
            frame.textures_delta.clear();
        }
        measured
    }

    fn touch_ev(id: u64, phase: TouchPhase, pos: Pos2) -> Event {
        Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        }
    }

    fn hud_rail_blocks(h: &Harness, pos: Pos2) -> bool {
        let layout = Layout::new(layout::Input {
            area: h.screen,
            size: vec2(1920.0, 1080.0),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 0.0,
        });
        layout.rail.is_some_and(|r| r.contains(pos))
    }

    impl Harness {
        fn tap_two(&mut self, a: Pos2, b: Pos2) {
            self.tick(vec![touch_ev(11, TouchPhase::Start, a), touch_ev(22, TouchPhase::Start, b)]);
            self.tick(vec![touch_ev(11, TouchPhase::End, a), touch_ev(22, TouchPhase::End, b)]);
        }
    }

    #[test]
    fn portrait_letterbox_second_finger_joins_pinch_and_pill_restores_fit() {
        let screen = area(411.0, 891.0);
        let mut h = Harness::new(screen, true);
        let fit = layout::picture_rect(screen, vec2(1920.0, 1080.0));
        let p1 = pos2(120.0, fit.center().y);
        let p2 = pos2(210.0, fit.bottom() + 45.0);
        assert!(!hud_rail_blocks(&h, p2), "p2 clear of rail");
        h.tick(vec![touch_ev(1, TouchPhase::Start, p1), touch_ev(2, TouchPhase::Start, p2)]);
        // Finger 1's initial landing hover Move is normal in direct touch; the
        // pinch itself and its lift must emit zero remote traffic.
        h.sent.clear();
        for step in 1..=8 {
            let k = step as f32 * 12.0;
            h.tick(vec![
                touch_ev(1, TouchPhase::Move, pos2(p1.x - k, p1.y - k * 0.3)),
                touch_ev(2, TouchPhase::Move, pos2(p2.x + k, p2.y + k * 0.3)),
            ]);
        }
        h.tick(vec![touch_ev(1, TouchPhase::End, p1), touch_ev(2, TouchPhase::End, p2)]);
        assert!(h.state.viewport.is_zoomed(), "pinch zoomed: {}", h.state.viewport.zoom);
        assert!(h.sent.is_empty(), "pinch zero remote traffic: {:?}", h.sent);
        assert_eq!(h.toggles, 0);
        h.tick(vec![]);
        let pill = zoom_pill_rect(screen);
        h.tap(pill.center());
        assert!(!h.state.viewport.is_zoomed());
        assert!(h.sent.is_empty(), "pill sent nothing: {:?}", h.sent);
    }

    #[test]
    fn parallel_two_finger_swipe_scrolls_remote_without_local_zoom() {
        let screen = area(411.0, 891.0);
        let mut h = Harness::new(screen, true);
        let fit = layout::picture_rect(screen, vec2(1920.0, 1080.0));
        let y0 = fit.center().y;
        let a0 = pos2(150.0, y0);
        let b0 = pos2(210.0, y0);
        h.tick(vec![touch_ev(1, TouchPhase::Start, a0), touch_ev(2, TouchPhase::Start, b0)]);
        for step in 1..=10 {
            let dy = step as f32 * -6.0;
            h.tick(vec![
                touch_ev(1, TouchPhase::Move, pos2(a0.x, a0.y + dy)),
                touch_ev(2, TouchPhase::Move, pos2(b0.x, b0.y + dy)),
            ]);
        }
        h.tick(vec![touch_ev(1, TouchPhase::End, pos2(a0.x, y0 - 60.0)), touch_ev(2, TouchPhase::End, pos2(b0.x, y0 - 60.0))]);
        assert!(!h.state.viewport.is_zoomed());
        assert!(h.sent.iter().any(|a| matches!(a, Action::Wheel { dy, .. } if *dy < 0)), "{}", h.sent.len());
        assert!(!h.sent.iter().any(|a| matches!(a, Action::Button { .. })));
        assert_eq!(h.toggles, 0);
    }

    #[test]
    fn two_finger_double_tap_zooms_without_right_click_and_back_resets_zoom() {
        let screen = area(411.0, 891.0);
        let mut h = Harness::new(screen, true);
        let c = screen.center();
        h.tap_two(c - vec2(20.0, 0.0), c + vec2(20.0, 0.0));
        h.tap_two(c - vec2(20.0, 0.0), c + vec2(20.0, 0.0));
        assert!(h.state.viewport.is_zoomed());
        assert!((h.state.viewport.zoom - 2.5).abs() < 1e-3);
        assert!(h.sent.iter().all(|a| !matches!(a, Action::Button { button: gesture::RIGHT, .. })));
        let mut chrome = super::super::hud::Hud::showing();
        assert!(h.state.back(&mut chrome));
        assert!(!h.state.viewport.is_zoomed());
        assert!(chrome.visible());
    }

    #[test]
    fn watching_mode_supports_local_pinch_zoom_and_clean_tap_still_toggles() {
        let screen = area(411.0, 891.0);
        let mut w = Harness::new(screen, false);
        let fit = layout::picture_rect(screen, vec2(1920.0, 1080.0));
        let a0 = pos2(160.0, fit.center().y);
        let b0 = pos2(220.0, fit.center().y);
        w.tick(vec![touch_ev(1, TouchPhase::Start, a0), touch_ev(2, TouchPhase::Start, b0)]);
        for step in 1..=8 {
            let k = step as f32 * 10.0;
            w.tick(vec![
                touch_ev(1, TouchPhase::Move, pos2(a0.x - k, a0.y)),
                touch_ev(2, TouchPhase::Move, pos2(b0.x + k, b0.y)),
            ]);
        }
        w.tick(vec![touch_ev(1, TouchPhase::End, pos2(a0.x - 80.0, a0.y)), touch_ev(2, TouchPhase::End, pos2(b0.x + 80.0, b0.y))]);
        assert!(w.state.viewport.is_zoomed());
        assert!(w.sent.is_empty());
        assert_eq!(w.toggles, 0);
        w.tap(screen.center());
        assert_eq!(w.toggles, 1);
    }
    #[test]
    fn trackpad_double_tap_zoom_keeps_target_spot_until_cursor_moves() {
        let screen = area(891.0, 411.0);
        let mut h = Harness::new(screen, true);
        h.gesture.set_mode(gesture::Mode::Trackpad);
        h.control.mode = gesture::Mode::Trackpad;
        h.gesture.set_cursor(pos2(0.5, 0.5));
        // Two-finger double tap near left third of screen, far from center cursor.
        let spot = pos2(screen.left() + 200.0, screen.center().y);
        h.tap_two(pos2(spot.x - 20.0, spot.y), pos2(spot.x + 20.0, spot.y));
        h.tap_two(pos2(spot.x - 20.0, spot.y), pos2(spot.x + 20.0, spot.y));
        assert!(h.state.viewport.is_zoomed());
        let center_after_zoom = h.state.viewport.center;
        h.tick(vec![]);
        h.tick(vec![]);
        assert_eq!(h.state.viewport.center, center_after_zoom, "idle frames do not yank viewport away from double-tap spot");
    }
}
