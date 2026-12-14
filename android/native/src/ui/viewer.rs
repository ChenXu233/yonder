//! The stream always owns the full viewport. Only the visible edge tools and
//! their open drawer intercept input; the trackpad pointer belongs to the stream.

use egui::{
    Align2, Color32, CornerRadius, Event, FontId, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, TouchPhase, Vec2, pos2, vec2,
};

use super::gesture::{self, Action, Gesture};
use super::icons::{Icon, paint_icon};
use super::keys;
use super::theme::{self, MUTED, SMALL, TEXT, TINY};
use super::transport::Tier;

/// What the viewer's controls asked for.
#[derive(Default)]
pub struct ViewerAction {
    pub close: bool,
    pub settings: bool,
    pub reconnect: bool,
    /// A tier picked from the strip.
    pub quality: Option<Tier>,
    pub toggle_cursor: bool,
    /// The other way of driving, from the 直接触控 / 触控板 button.
    pub toggle_mode: bool,
    /// A key chip, by HID usage: sent with whatever modifiers are latched.
    pub key: Option<u32>,
    /// A modifier chip: latches on or off.
    pub toggle_modifier: Option<u32>,
    /// Open the phone’s input method, not the shortcut keypad.
    pub keyboard: bool,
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
    /// The tier the viewer's strip marks as chosen.
    pub held: Tier,
    pub error: &'a str,
    /// When false, only the edge handle remains.
    pub chrome: bool,
    pub alias: String,
    /// What the host granted and who holds the control token.
    pub control: Control,
    /// The 触控板 pointer, normalized to the picture. Drawn only while the
    /// token is held in that mode: a finger cannot see where it is aiming.
    pub cursor: Option<egui::Pos2>,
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

/// The state the toggle paints itself in.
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
    fn holding(&self) -> bool {
        self.state == ControlState::Holding && self.blocked().is_none()
    }

    /// Why control is not available, in one sentence; empty when it is.
    pub fn blocked(&self) -> Option<&str> {
        if !self.granted {
            return Some("这台设备没有共享键鼠控制");
        }
        self.held_by.as_deref()
    }
}

/// The picture, letterboxed into `area` at its own aspect ratio: the picture
/// is never stretched, because a stretched remote desktop misplaces the
/// cursor and makes text unreadable.
pub fn picture_rect(area: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return area;
    }
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let drawn = size * scale;
    Rect::from_center_size(area.center(), drawn)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drawer {
    Operations,
    Shortcuts,
}

/// All coordinates are in points. Painting and routing share this exact snapshot,
/// including on the frame which opens or closes a drawer.
#[derive(Clone, Copy)]
struct Hud {
    rail: Rect,
    horizontal: bool,
    step: f32,
    panel: Option<Rect>,
    stats: Option<Rect>,
}

const TOOL: f32 = 50.0;
const GAP: f32 = 6.0;
const PAD: f32 = 12.0;
const ROW: f32 = 39.0;
const CAPTION: f32 = 20.0;

impl Hud {
    fn layout(
        area: Rect,
        target: Rect,
        tools: usize,
        drawer: Option<Drawer>,
        holding: bool,
    ) -> Self {
        let band = (area.bottom() - target.bottom()).max(0.0);
        let hidden = tools == 0;
        let length = if hidden { 60.0 } else { TOOL * tools as f32 };
        let width = if hidden { 26.0 } else { TOOL };
        // In portrait, use the lower letterbox. A shallow band can still hold
        // the tools sideways without touching the desktop.
        let horizontal =
            !hidden && band >= width && band < tools as f32 * 42.0 && area.width() >= length;
        let height = if !horizontal && band >= tools as f32 * 42.0 && !hidden {
            length.min(band)
        } else {
            length.min(area.height())
        };
        let step = if horizontal {
            TOOL
        } else {
            height / tools.max(1) as f32
        };
        let y = if band >= height {
            area.bottom() - band * 0.5
        } else {
            area.center().y
        };
        let rail = if horizontal {
            Rect::from_min_size(area.max - vec2(length, width), vec2(length, width))
        } else {
            let size = vec2(width.min(area.width()), height);
            Rect::from_center_size(pos2(area.right() - size.x * 0.5, y), size)
        };
        let panel = drawer.map(|kind| {
            let right = if horizontal {
                area.right()
            } else {
                rail.left() - GAP
            };
            let bottom = if horizontal {
                rail.top() - GAP
            } else {
                area.bottom()
            };
            let width = (right - area.left()).clamp(0.0, 274.0);
            let rows = match kind {
                Drawer::Operations => {
                    let common = 2.0 * CAPTION + 3.0 * ROW + 4.0 * GAP;
                    if holding {
                        common + ROW + CAPTION + 2.0 * GAP
                    } else {
                        common
                    }
                }
                Drawer::Shortcuts => ROW * 3.0 + CAPTION + GAP * 3.0,
            };
            let height = (rows + 2.0 * PAD).min((bottom - area.top()).max(0.0));
            let top = (rail.center().y - height * 0.5)
                .min(bottom - height)
                .max(area.top());
            Rect::from_min_size(pos2(right - width, top), vec2(width, height))
        });
        Self {
            rail,
            horizontal,
            step,
            panel,
            stats: None,
        }
    }

    fn contains(&self, pos: Pos2) -> bool {
        self.rail.contains(pos)
            || self.panel.is_some_and(|r| r.contains(pos))
            || self.stats.is_some_and(|r| r.contains(pos))
    }

    fn tool(&self, index: usize) -> Rect {
        let (step, size) = if self.horizontal {
            (vec2(self.step, 0.0), vec2(self.step, self.rail.height()))
        } else {
            (vec2(0.0, self.step), vec2(self.rail.width(), self.step))
        };
        Rect::from_min_size(self.rail.min + step * index as f32, size)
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
fn drive(
    events: &[Event],
    gesture: &mut Gesture,
    mouse: &mut Mouse,
    target: Rect,
    hud: &Hud,
) -> Vec<Action> {
    let free = |pos| target.contains(pos) && !hud.contains(pos);
    let now = std::time::Instant::now();
    let mut out = Vec::new();
    let mut events = events.iter().peekable();
    while let Some(event) = events.next() {
        match *event {
            Event::Touch { id, phase, pos, .. } => {
                // egui-winit appends the primary finger’s echoes immediately
                // after Touch. Do not drop unrelated mouse events in the frame.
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
                let local = (pos - target.min).to_pos2();
                match phase {
                    TouchPhase::Start if free(pos) && mouse.held == 0 => {
                        out.extend(gesture.down(id.0, local, target.size(), now));
                    }
                    TouchPhase::Start => {}
                    TouchPhase::Move => out.extend(gesture.moved(id.0, local, target.size(), now)),
                    TouchPhase::End => out.extend(gesture.up(id.0, local, target.size(), now)),
                    TouchPhase::Cancel => out.extend(gesture.cancel(id.0)),
                }
            }
            Event::WindowFocused(false) => {
                mouse.release(&mut out);
                out.extend(gesture.release());
                break;
            }
            Event::PointerMoved(pos) => {
                mouse.at = Some(pos);
                if mouse.held != 0 || (free(pos) && mouse.local == 0 && !gesture.active()) {
                    Mouse::aim(pos, target, gesture, &mut out);
                }
            }
            Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => {
                mouse.at = Some(pos);
                let button = BUTTONS[button as usize];
                if pressed {
                    if (mouse.held | mouse.local) & button != 0 {
                        continue;
                    }
                    if !free(pos) || gesture.active() {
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
                Mouse::aim(pos, target, gesture, &mut out);
                out.push(Action::Button {
                    button,
                    down: pressed,
                });
            }
            Event::PointerGone => mouse.release(&mut out),
            Event::MouseWheel { unit, delta, .. }
                if mouse.at.is_some_and(free) && mouse.local == 0 && !gesture.active() =>
            {
                let units = match unit {
                    egui::MouseWheelUnit::Point => gesture::WHEEL_UNITS_PER_POINT,
                    egui::MouseWheelUnit::Line => 120.0,
                    egui::MouseWheelUnit::Page => target.height() * gesture::WHEEL_UNITS_PER_POINT,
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

#[derive(Clone, Default)]
struct ViewerState {
    drawer: Option<Drawer>,
    mouse: Mouse,
}

/// A background tap toggles the HUD when watching. With control, the desktop
/// belongs to the host; only the handle and unused letterbox toggle the HUD.
pub fn picture(
    ui: &mut egui::Ui,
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
    let target = picture_rect(area, view.size);
    let texture = view
        .texture
        .filter(|_| view.size.x > 0.0 && view.size.y > 0.0);
    let holding = view.control.holding();
    let state_id = ui.id().with("viewer");
    let mut state = ui
        .data(|data| data.get_temp::<ViewerState>(state_id))
        .unwrap_or_default();
    if !view.chrome || (!holding && state.drawer == Some(Drawer::Shortcuts)) {
        state.drawer = None;
    }
    let tools: &[(Icon, &str)] = if texture.is_none() {
        state.drawer = None;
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
            (Icon::Keyboard, "输入法"),
            (Icon::Shortcuts, "快捷键"),
            (Icon::Collapse, "收起"),
        ]
    } else {
        &[(Icon::Sliders, "操作"), (Icon::Collapse, "收起")]
    };
    let count = if view.chrome { tools.len() } else { 0 };
    let mut hud = Hud::layout(area, target, count, state.drawer, holding);
    if let Some(texture) = texture {
        ui.painter().image(
            texture.id(),
            target,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if let Some(at) = view.cursor {
            draw_cursor(ui, target, at);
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
    let opened = state.drawer;
    if view.chrome {
        hud.stats = stats(ui, area, target, &view, &hud);
        if let (Some(panel), Some(kind)) = (hud.panel, opened) {
            drawer(ui, panel, kind, &view, action);
        }
        edge(ui, hud.rail);
        for (index, &(icon, label)) in tools.iter().enumerate() {
            let kind = match icon {
                Icon::Sliders => Some(Drawer::Operations),
                Icon::Shortcuts => Some(Drawer::Shortcuts),
                _ => None,
            };
            let selected = kind.is_some() && kind == opened;
            let marked = (icon == Icon::Sliders && holding)
                || (icon == Icon::Shortcuts && !view.latched.is_empty());
            if tool(ui, hud.tool(index), icon, label, selected, marked) {
                state.drawer = if selected { None } else { kind };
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
        edge(ui, hud.rail);
        if tool(ui, hud.rail, Icon::Expand, "展开工具", false, false) {
            *tapped = true;
        }
    }

    if background.clicked()
        && let Some(pos) = background.interact_pointer_pos()
        && !hud.rail.contains(pos)
        && !hud.panel.is_some_and(|r| r.contains(pos))
    {
        if opened.is_some() {
            state.drawer = None;
        } else if !holding || !target.contains(pos) || texture.is_none() {
            *tapped = true;
        }
    }
    let interrupt = action.close || action.reconnect || action.settings || action.keyboard;
    if interrupt || *tapped {
        state.drawer = None;
    }
    action.interacting = opened.is_some()
        || state.drawer.is_some()
        || ui.input(|i| {
            i.pointer.press_origin().is_some_and(|p| hud.contains(p))
                || (i.pointer.any_released()
                    && i.pointer.interact_pos().is_some_and(|p| hud.contains(p)))
        });
    if opened != state.drawer || *tapped {
        ui.ctx().request_repaint();
    }

    if let Some(gesture) = gesture {
        // The first click outside a drawer dismisses it, never the remote
        // window behind it. Release any capture before opening the IME, a
        // drawer or another page — the corresponding up may never arrive.
        let focused = ui.input(|i| i.focused);
        let can_drive = holding
            && texture.is_some()
            && focused
            && !interrupt
            && opened.is_none()
            && state.drawer.is_none();
        let out = if can_drive {
            ui.input(|i| drive(&i.events, gesture, &mut state.mouse, target, &hud))
        } else {
            let mut out = gesture.release();
            state.mouse.release(&mut out);
            out
        };
        if gesture.active() {
            ui.ctx().request_repaint_after(gesture::LONG_PRESS);
        }
        if view.cursor.is_some() && out.iter().any(|a| matches!(a, Action::Move { .. })) {
            ui.ctx().request_repaint();
        }
        if !out.is_empty() {
            send(&out);
        }
    }
    ui.data_mut(|data| data.insert_temp(state_id, state));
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

const BLUE: Color32 = Color32::from_rgb(142, 194, 255);
const OUTLINE: Stroke = Stroke {
    width: 0.8,
    color: Color32::from_rgb(66, 79, 98),
};

fn edge(ui: &egui::Ui, rect: Rect) {
    let corners = CornerRadius {
        nw: 13,
        sw: 13,
        ne: 0,
        se: 0,
    };
    ui.painter().rect(
        rect,
        corners,
        Color32::from_rgba_unmultiplied(19, 25, 35, 235),
        OUTLINE,
        StrokeKind::Inside,
    );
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
        BLUE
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

/// Size the wash to the text, not to the width of a pillar. On black the
/// numbers need no wash at all; on a bright desktop they need one.
fn stats(ui: &egui::Ui, area: Rect, target: Rect, view: &Picture<'_>, hud: &Hud) -> Option<Rect> {
    let mut lines = view
        .stats
        .lines()
        .enumerate()
        .map(|(i, text)| (text, if i == 0 { theme::GREEN } else { TEXT }))
        .collect::<Vec<_>>();
    if let Some(reason) = view.control.blocked() {
        lines.push((reason, theme::AMBER));
    } else if view.control.state == ControlState::Asking {
        lines.push(("正在请求控制…", theme::AMBER));
    }
    if !view.error.is_empty() {
        lines.push((view.error, theme::RED));
    }
    if lines.is_empty() {
        return None;
    }
    let p = ui.painter();
    // Keep even a long refusal or transport error compact.
    let width = (area.width() - TOOL - 20.0).clamp(1.0, 226.0);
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
    let rect = Rect::from_min_size(area.min, size + padding * 2.0).intersect(area);
    if hud.panel.is_some_and(|r| r.intersects(rect)) {
        return None;
    }
    if rect.intersects(target) {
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

/// Rows are fixed touch targets. Only a genuinely short window (for example
/// with the IME up) scrolls; clipping is also the hit-test boundary.
fn drawer(
    ui: &mut egui::Ui,
    rect: Rect,
    kind: Drawer,
    view: &Picture<'_>,
    action: &mut ViewerAction,
) {
    ui.painter().rect(
        rect,
        14,
        Color32::from_rgba_unmultiplied(19, 25, 35, 248),
        OUTLINE,
        StrokeKind::Inside,
    );
    let inner = rect.shrink(PAD);
    if !inner.is_positive() {
        return;
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(inner);
    child.spacing_mut().item_spacing = Vec2::splat(GAP);
    egui::ScrollArea::vertical()
        .id_salt(("viewer-drawer", kind as u8))
        .auto_shrink([false, true])
        .show(&mut child, |ui| match kind {
            Drawer::Operations => operations(ui, view, action),
            Drawer::Shortcuts => shortcuts(ui, view, action),
        });
}

fn row(ui: &mut egui::Ui, count: usize) -> impl Fn(usize) -> Rect + use<> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let stride = (rect.width() + GAP) / count as f32;
    move |index| {
        Rect::from_min_size(
            rect.min + vec2(index as f32 * stride, 0.0),
            vec2(stride - GAP, ROW),
        )
    }
}

fn caption(ui: &mut egui::Ui, title: &str, note: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), CAPTION), Sense::hover());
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
    job.wrap =
        egui::text::TextWrapping::truncate_at_width((note.left() - rect.left() - GAP).max(1.0));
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
        if picked { BLUE } else { color },
    );
    response.clicked()
}

fn operations(ui: &mut egui::Ui, view: &Picture<'_>, action: &mut ViewerAction) {
    let holding = view.control.holding();
    let status = match view.control.state {
        ControlState::Holding if holding => "控制中",
        ControlState::Asking => "请求中…",
        ControlState::Viewing | ControlState::Holding => "观看中",
    };
    let title = if view.alias.is_empty() {
        "远端画面"
    } else {
        &view.alias
    };
    caption(ui, title, status, if holding { theme::GREEN } else { BLUE });
    if holding {
        let buttons = row(ui, 2);
        for (i, mode) in [gesture::Mode::Direct, gesture::Mode::Trackpad]
            .into_iter()
            .enumerate()
        {
            let chosen = view.control.mode == mode;
            if chip(ui, buttons(i), mode.label(), chosen, TEXT) && !chosen {
                action.toggle_mode = true;
            }
        }
        let hint = match view.control.mode {
            gesture::Mode::Direct => "轻点左键 · 长按右键 · 双指滚动",
            gesture::Mode::Trackpad => "单指移动 · 长按拖动 · 双指点按右键",
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), CAPTION), Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            hint,
            FontId::proportional(TINY),
            MUTED,
        );
    }
    caption(ui, view.summary, view.limit, MUTED);
    let tiers = row(ui, Tier::STRIP.len());
    for (i, tier) in Tier::STRIP.into_iter().enumerate() {
        let chosen = tier == view.held;
        if chip(ui, tiers(i), tier.label(), chosen, TEXT) && !chosen {
            action.quality = Some(tier);
        }
    }
    let stream = row(ui, 3);
    action.toggle_cursor = chip(ui, stream(0), "显隐光标", false, TEXT);
    action.settings = chip(ui, stream(1), "观看设置", false, TEXT);
    action.reconnect = chip(ui, stream(2), "重连", false, TEXT);
    let session = row(ui, 1);
    action.close = chip(ui, session(0), "断开连接", false, theme::RED);
}

fn shortcuts(ui: &mut egui::Ui, view: &Picture<'_>, action: &mut ViewerAction) {
    caption(ui, "快捷键", "点亮修饰键以组合", MUTED);
    let mut buttons = row(ui, 5);
    for (i, key) in keys::MODIFIERS.iter().chain(keys::BAR).enumerate() {
        if i > 0 && i % 5 == 0 {
            buttons = row(ui, 5);
        }
        if chip(
            ui,
            buttons(i % 5),
            key.label,
            view.latched.contains(&key.usage),
            if i < keys::MODIFIERS.len() {
                BLUE
            } else {
                TEXT
            },
        ) {
            if i < keys::MODIFIERS.len() {
                action.toggle_modifier = Some(key.usage);
            } else {
                action.key = Some(key.usage);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height))
    }

    /// The picture keeps its aspect ratio inside the panel: a phone is not
    /// always the shape of the remote desktop.
    #[test]
    fn the_picture_is_letterboxed_not_stretched() {
        let area = area(400.0, 800.0);
        // A 16:9 stream in a tall panel fits the width, and is centred.
        let drawn = picture_rect(area, vec2(1920.0, 1080.0));
        assert!((drawn.width() - 400.0).abs() < 0.01);
        assert!((drawn.height() - 225.0).abs() < 0.01);
        assert!((drawn.center().y - 400.0).abs() < 0.01);
    }

    /// A 4:3 stream in a wide panel fits the height instead.
    #[test]
    fn a_taller_picture_fits_the_height() {
        let area = area(1600.0, 600.0);
        let drawn = picture_rect(area, vec2(1024.0, 768.0));
        assert!((drawn.height() - 600.0).abs() < 0.01);
        assert!((drawn.width() - 800.0).abs() < 0.01);
        assert!((drawn.center().x - 800.0).abs() < 0.01);
    }

    /// Before the first frame there is no size to keep; the panel is used.
    #[test]
    fn an_unknown_picture_size_fills_the_panel() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 800.0));
        assert_eq!(picture_rect(area, egui::Vec2::ZERO), area);
    }

    #[test]
    fn normal_landscape_and_portrait_keep_the_rail_off_the_desktop() {
        for screen in [area(891.0, 411.0), area(411.0, 891.0), area(360.0, 540.0)] {
            let target = picture_rect(screen, vec2(1920.0, 1080.0));
            for count in [0, 3, 4] {
                let hud = Hud::layout(screen, target, count, None, count == 4);
                assert_eq!(hud.rail.right(), screen.right());
                assert_eq!(hud.rail.intersect(target).area(), 0.0);
                for index in 0..count {
                    let cell = hud.tool(index);
                    assert!(cell.height() >= 40.0 && cell.width() >= 40.0);
                    assert!(hud.contains(cell.center()));
                }
            }
        }
    }

    #[test]
    fn only_drawn_controls_block_the_desktop() {
        let screen = area(640.0, 360.0);
        let mut hud = Hud::layout(screen, screen, 4, Some(Drawer::Operations), true);
        hud.stats = Some(area(80.0, 60.0));
        let panel = hud.panel.unwrap();
        let tool = hud.tool(0).center();
        assert!(
            hud.contains(tool) && hud.contains(panel.center()) && hud.contains(pos2(20.0, 25.0))
        );
        assert!(!hud.contains(screen.center_top()));
        assert!(!hud.contains(screen.center_bottom()));
        let folded = Hud::layout(screen, screen, 0, None, true);
        assert!(folded.contains(folded.rail.center()));
        assert!(
            !folded.contains(tool)
                && !folded.contains(panel.center())
                && !folded.contains(pos2(20.0, 25.0))
        );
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
        let target = picture_rect(screen, vec2(640.0, 360.0));
        let hud = Hud::layout(screen, target, 4, None, true);
        let mut mouse = Mouse::default();
        let at = pos2(240.0, 180.0);
        let moved = Action::Move { x: 0.25, y: 0.5 };
        assert_eq!(
            drive(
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
            drive(&[wheel(0.5, -1.0)], &mut gesture, &mut mouse, target, &hud),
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
                drive(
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
                drive(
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
        let hud = Hud::layout(target, target, 4, Some(Drawer::Shortcuts), true);
        let local = hud.panel.unwrap().center();
        let remote = pos2(120.0, 120.0);
        let key = PointerButton::Primary;
        let local_drag = [
            Event::PointerMoved(local),
            wheel(1.0, 1.0),
            button(local, key, true),
            Event::PointerMoved(remote),
            button(remote, key, false),
        ];
        assert!(drive(&local_drag, &mut gesture, &mut mouse, target, &hud).is_empty());
        for lost in [Event::PointerGone, Event::WindowFocused(false)] {
            drive(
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
                drive(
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
        let hud = Hud::layout(target, target, 4, None, true);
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
        assert!(
            drive(
                &tap(hud.rail.center()),
                &mut gesture,
                &mut mouse,
                target,
                &hud
            )
            .is_empty()
        );
        let out = drive(
            &tap(target.center()),
            &mut gesture,
            &mut mouse,
            target,
            &hud,
        );
        assert_eq!(out.len(), 4);
        assert_eq!(
            out[1],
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

    #[test]
    fn drawer_dismissal_and_keyboard_are_local_even_without_letterboxing() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "desktop",
            egui::ColorImage::filled([16, 9], Color32::GRAY),
            Default::default(),
        );
        let screen = area(640.0, 360.0);
        let rail = Hud::layout(screen, screen, 4, None, true);
        let at = pos2(120.0, 110.0);
        let mut gesture = Gesture::default();
        let mut tick = |events: Vec<Event>, chrome: bool| {
            let mut out = Vec::new();
            let mut action = ViewerAction::default();
            let mut tapped = false;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut rendered = ctx.run_ui(input, |ui| {
                picture(
                    ui,
                    Picture {
                        texture: Some(&texture),
                        size: screen.size(),
                        connecting: false,
                        status: "",
                        stats: "P2P · UDP",
                        summary: "超清",
                        limit: "",
                        held: Tier::High,
                        error: "",
                        chrome,
                        alias: "test".to_owned(),
                        control: Control {
                            state: ControlState::Holding,
                            ..Default::default()
                        },
                        cursor: None,
                        latched: &[],
                    },
                    &mut action,
                    &mut tapped,
                    Some(&mut gesture),
                    &mut |events| out.extend_from_slice(events),
                );
            });
            rendered.textures_delta.clear();
            (action, tapped, out)
        };
        let press = |p| {
            vec![
                Event::PointerMoved(p),
                button(p, PointerButton::Primary, true),
            ]
        };
        let lift = |p| vec![button(p, PointerButton::Primary, false)];
        let operations = rail.tool(0).center();
        let keyboard = rail.tool(1).center();
        tick(vec![], true);
        assert!(tick(press(operations), true).2.is_empty());
        assert!(tick(lift(operations), true).0.interacting);
        assert!(tick(vec![], true).0.interacting);
        assert!(tick(press(at), true).2.is_empty());
        let (_, tapped, out) = tick(lift(at), true);
        assert!(!tapped && out.is_empty());
        assert!(!tick(vec![], true).0.interacting);
        assert!(tick(press(at), true).2.contains(&Action::Button {
            button: 1,
            down: true
        }));
        assert!(tick(lift(at), true).2.contains(&Action::Button {
            button: 1,
            down: false
        }));
        // A real finger on the picture can be held while another input
        // asks for the keyboard. The outstanding press must be released.
        let touch = Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(3),
            phase: TouchPhase::Start,
            pos: at,
            force: None,
        };
        assert!(tick(vec![touch], true).2.contains(&Action::Button {
            button: 1,
            down: true
        }));
        assert!(tick(press(keyboard), true).2.is_empty());
        let (action, tapped, out) = tick(lift(keyboard), true);
        assert!(action.keyboard && !tapped);
        assert_eq!(
            out,
            [Action::Button {
                button: 1,
                down: false
            }]
        );
        let handle = Hud::layout(screen, screen, 0, None, true).rail.center();
        tick(vec![], false);
        assert!(tick(press(handle), false).2.is_empty());
        let (_, tapped, out) = tick(lift(handle), false);
        assert!(tapped && out.is_empty());
        assert!(tick(press(operations), false).2.contains(&Action::Button {
            button: 1,
            down: true
        }));
        assert!(
            tick(vec![Event::WindowFocused(false)], false)
                .2
                .contains(&Action::Button {
                    button: 1,
                    down: false
                })
        );
    }
}
