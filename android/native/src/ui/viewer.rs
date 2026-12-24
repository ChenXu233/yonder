//! The stream always owns the full viewport. Only the visible edge tools and
//! their open sheet intercept input; the trackpad pointer belongs to the
//! stream.
//!
//! Where those tools sit is [`super::layout`]'s business, and what the sheet
//! offers is [`super::panels`]'s. This module paints what those two decide and
//! turns a finger into the host's keyboard and mouse.

use crate::ui::theme::pal;
use egui::{
    Align2, Color32, CornerRadius, Event, FontId, PointerButton, Pos2, Rect, Sense, Stroke,
    StrokeKind, TouchPhase, Vec2, pos2, vec2,
};

use super::gesture::{self, Action, Gesture, LocalEvent};
use super::icons::{Icon, paint_icon};
use super::keys;
use super::layout::{self, Layout, Sheet};
use super::panels::{self, Section, Slot, Typing};
use super::theme::{self, SMALL, TINY};
use super::trackpad::{self, Trackpad};
use super::transport::Tier;
use super::viewport::{Viewport, ZoomPreset};
use crate::lifecycle_core::{CapsuleKind, CapsuleTapAction, CapsuleView, ViewerOrientationChoice};
use std::collections::BTreeMap;

/// Action triggered by tapping a resident audio status badge in the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioBadgeAction {
    ToggleMic,
    CancelMicWait,
    ToggleMute,
}

/// Snapshot fed from the root app each frame into the viewer's context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioBadgesInput {
    pub mic_on: bool,
    pub mic_starting: bool,
    pub mic_waiting_perm: bool,
    pub muted: bool,
    pub zh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioBadgeTone {
    Active,
    Warn,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioBadgeItem {
    pub text: &'static str,
    pub action: AudioBadgeAction,
    pub tone: AudioBadgeTone,
}

/// Build up to two resident badges: microphone state first, then muted state.
pub fn viewer_audio_badges(input: &AudioBadgesInput) -> Vec<AudioBadgeItem> {
    let zh = input.zh;
    let mut out = Vec::with_capacity(2);
    if input.mic_on {
        out.push(AudioBadgeItem {
            text: if zh {
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).mic_up_active
            } else {
                "Mic on · tap to stop"
            },
            action: AudioBadgeAction::ToggleMic,
            tone: AudioBadgeTone::Active,
        });
    } else if input.mic_starting {
        out.push(AudioBadgeItem {
            text: if zh {
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).mic_starting
            } else {
                "Starting mic…"
            },
            action: AudioBadgeAction::ToggleMic,
            tone: AudioBadgeTone::Warn,
        });
    } else if input.mic_waiting_perm {
        out.push(AudioBadgeItem {
            text: if zh {
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).mic_perm_pending
            } else {
                "Mic perm · cancel"
            },
            action: AudioBadgeAction::CancelMicWait,
            tone: AudioBadgeTone::Warn,
        });
    }
    if input.muted {
        out.push(AudioBadgeItem {
            text: if zh {
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).mic_muted_tap
            } else {
                "Muted · unmute"
            },
            action: AudioBadgeAction::ToggleMute,
            tone: AudioBadgeTone::Neutral,
        });
    }
    out
}

fn audio_badges_input_id() -> egui::Id {
    egui::Id::new("yonder-viewer-audio-badges-input")
}

/// Store the per-frame audio badge input in egui temp memory.
pub fn set_audio_badges_input(ctx: &egui::Context, input: AudioBadgesInput) {
    ctx.data_mut(|d| d.insert_temp(audio_badges_input_id(), input));
}

/// Read the per-frame audio badge input (defaults to all-off).
pub fn audio_badges_input(ctx: &egui::Context) -> AudioBadgesInput {
    ctx.data(|d| {
        d.get_temp::<AudioBadgesInput>(audio_badges_input_id())
            .unwrap_or_default()
    })
}

/// Non-overlapping rects for audio badges inside `hud.safe`, avoiding every
/// `hud.regions()` rect (bar, rail, handle, sheet, readout, registered capsules
/// such as W-11's control capsule), the mouse pad, zoom pill and `extra_avoid`.
/// Every returned rect is exactly 48dp tall and at least 48dp wide, with >=8dp
/// clear separation from occupied rects and from each other.
pub fn viewer_audio_badge_rects(
    hud: &Layout,
    pad: Option<Rect>,
    pill: Option<Rect>,
    extra_avoid: &[Rect],
    items: &[AudioBadgeItem],
) -> Vec<Rect> {
    if items.is_empty() || !hud.safe.is_positive() {
        return Vec::new();
    }
    let max_w = (hud.safe.width() - 16.0).clamp(48.0, 248.0);
    let sizes: Vec<Vec2> = items
        .iter()
        .take(2)
        .map(|it| {
            let w = (it.text.chars().count() as f32 * 12.0 + 38.0)
                .clamp(104.0, 248.0)
                .min(max_w)
                .max(48.0);
            vec2(w, 48.0)
        })
        .collect();
    let mut occ: Vec<Rect> = hud.regions().collect();
    occ.extend(pad);
    occ.extend(pill);
    occ.extend(extra_avoid.iter().copied());
    crate::ui::notices_ui::place_overlay_items(hud.safe, &sizes, 2, hud.safe.height(), &occ)
}

#[cfg(test)]
pub fn w13_badge_rects_id() -> egui::Id {
    egui::Id::new("w13-audio-badge-rects")
}

#[cfg(test)]
pub fn w13_avoid_rects_id() -> egui::Id {
    egui::Id::new("w13-audio-badge-avoid-rects")
}

#[cfg(test)]
pub fn last_audio_badge_rects(ctx: &egui::Context) -> Vec<Rect> {
    ctx.data(|d| {
        d.get_temp::<Vec<Rect>>(w13_badge_rects_id())
            .unwrap_or_default()
    })
}

#[cfg(test)]
pub fn last_audio_badge_avoid_rects(ctx: &egui::Context) -> Vec<Rect> {
    ctx.data(|d| {
        d.get_temp::<Vec<Rect>>(w13_avoid_rects_id())
            .unwrap_or_default()
    })
}

/// Paint one opaque-wash audio badge; returns `true` on tap.
pub fn paint_audio_badge(ui: &mut egui::Ui, rect: Rect, item: &AudioBadgeItem) -> bool {
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        let mut v = d
            .get_temp::<Vec<Rect>>(w13_badge_rects_id())
            .unwrap_or_default();
        v.push(rect);
        d.insert_temp(w13_badge_rects_id(), v);
    });
    let response = ui.interact(
        rect,
        ui.id().with(("viewer-audio-badge", item.text)),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), item.text)
    });
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let theme_pal = theme::pal();
    ui.painter().rect_filled(rect, 10.0, theme_pal.wash);
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.5, theme_pal.border_focus),
        StrokeKind::Inside,
    );
    let dot_color = match item.tone {
        AudioBadgeTone::Active => theme_pal.green,
        AudioBadgeTone::Warn => theme_pal.amber,
        AudioBadgeTone::Neutral => theme_pal.accent_text,
    };
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        4.5,
        dot_color,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        item.text.to_owned(),
        FontId::proportional(SMALL),
        theme_pal.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 32.0).max(8.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(rect.left() + 22.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme_pal.text,
    );
    response.clicked()
}

/// Per-frame snapshot for the W-14 resident transfer badge (pure egui data).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferBadgeInput {
    pub active: usize,
    pub zh: bool,
}

fn transfer_badge_input_id() -> egui::Id {
    egui::Id::new("yonder-viewer-transfer-badge-input")
}

#[allow(dead_code)] // Called by root pages each frame; exercised via set_transfer_badge_input in tests.
pub fn set_transfer_badge_input(ctx: &egui::Context, input: TransferBadgeInput) {
    ctx.data_mut(|d| d.insert_temp(transfer_badge_input_id(), input));
}

pub fn transfer_badge_input(ctx: &egui::Context) -> TransferBadgeInput {
    ctx.data(|d| {
        d.get_temp::<TransferBadgeInput>(transfer_badge_input_id())
            .unwrap_or_default()
    })
}

pub fn transfer_badge_label(input: &TransferBadgeInput) -> String {
    if input.zh {
        crate::i18n::viewer::fmt_transferring_badge(crate::i18n::lang(), input.active)
    } else {
        format!("Transferring {}", input.active)
    }
}

/// Resident transfer badge rect inside `hud.safe` with >=8dp separation from
/// every HUD region (including already-registered capsules), mouse pad, zoom
/// pill and `extra_avoid`. Exactly 48dp tall and >=48dp wide; `None` when idle.
pub fn viewer_transfer_badge_rect(
    hud: &Layout,
    pad: Option<Rect>,
    pill: Option<Rect>,
    extra_avoid: &[Rect],
    input: &TransferBadgeInput,
) -> Option<Rect> {
    if input.active == 0 || !hud.safe.is_positive() {
        return None;
    }
    let label = transfer_badge_label(input);
    let max_w = (hud.safe.width() - 16.0).clamp(48.0, 224.0);
    let w = (label.chars().count() as f32 * 11.0 + 36.0)
        .clamp(96.0, 224.0)
        .min(max_w)
        .max(48.0);
    let h = 48.0f32;
    let mut occ: Vec<Rect> = hud.regions().collect();
    occ.extend(pad);
    occ.extend(pill);
    occ.extend(extra_avoid.iter().copied());
    let occ: Vec<Rect> = occ.into_iter().filter(|r| r.is_positive()).collect();

    let min_x = hud.safe.left() + 4.0;
    let max_x = (hud.safe.right() - w - 4.0).max(min_x);
    let min_y = hud.safe.top() + 4.0;
    let max_y = (hud.safe.bottom() - h - 4.0).max(min_y);

    let xs = [
        min_x,
        max_x,
        hud.safe.center().x - w * 0.5,
        hud.safe.left() + hud.safe.width() * 0.28 - w * 0.5,
        hud.safe.left() + hud.safe.width() * 0.72 - w * 0.5,
    ];
    let mut ys: Vec<f32> = vec![max_y, min_y];
    let mut gy = max_y;
    while gy >= min_y {
        ys.push(gy);
        gy -= h + 8.0;
    }
    for r in &occ {
        ys.push(r.top() - 8.0 - h);
        ys.push(r.bottom() + 8.0);
        ys.push(r.top() - h);
        ys.push(r.bottom());
    }
    ys.sort_by(|a, b| b.total_cmp(a));
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);

    // Pass 1: >=8dp clear separation from every occupied rect.
    // Pass 2: non-overlapping fallback ("间距 >=8dp 或不相交") for crowded 360dp-tall screens.
    for pass_gap in [8.0_f32, 0.0_f32] {
        for x in xs {
            for y in &ys {
                let cx = x.clamp(min_x, max_x);
                let cy = y.clamp(min_y, max_y);
                let r = Rect::from_min_size(pos2(cx, cy), vec2(w, h));
                let fits = occ.iter().all(|o| {
                    if pass_gap > 0.0 {
                        let ox = (o.left() - r.right()).max(r.left() - o.right());
                        let oy = (o.top() - r.bottom()).max(r.top() - o.bottom());
                        ox >= pass_gap - 0.01 || oy >= pass_gap - 0.01
                    } else {
                        r.intersect(*o).area() <= 0.0
                    }
                });
                if fits {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// Paint the resident transfer badge; returns `true` on tap.
pub fn paint_transfer_badge(ui: &mut egui::Ui, rect: Rect, label: &str) -> bool {
    let response = ui.interact(rect, egui::Id::new("viewer-transfer-badge"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let theme_pal = theme::pal();
    ui.painter().rect_filled(rect, 10.0, theme_pal.wash);
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.5, theme_pal.accent_light),
        StrokeKind::Inside,
    );
    ui.painter().circle_filled(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        5.0,
        theme_pal.accent_light,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        FontId::proportional(SMALL),
        theme_pal.text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 32.0).max(8.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(rect.left() + 26.0, rect.center().y - galley.size().y * 0.5),
        galley,
        theme_pal.text,
    );
    let response = crate::ui::controls::annotate(
        response,
        label,
        crate::a11y_core::A11yRole::Button,
        None,
        false,
    );
    response.clicked()
}

/// What the viewer's controls asked for.
#[derive(Default)]
pub struct ViewerAction {
    pub close: bool,
    /// Unified Back request from the bar/tool rail back button.
    pub back: bool,
    /// Explicit leave/disconnect request from the fixed sheet button.
    pub leave_session: bool,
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
    pub toggle_natural_scroll: bool,
    pub trackpad_sensitivity: Option<f32>,
    pub consumed_latch: bool,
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
    /// Session-local orientation choice picked in the operations sheet (memory only).
    pub orientation_choice: Option<ViewerOrientationChoice>,
    /// Tap on the resident control capsule.
    pub capsule_tap: Option<CapsuleTapAction>,
    /// W-12 notice stack UI events collected from the resident overlay.
    pub notice_events: Vec<crate::ui::notices_ui::NoticeUiEvent>,
    /// W-12 clipboard card / progress capsule UI events.
    pub clipboard_events: Vec<crate::ui::notices_ui::ClipboardUiEvent>,
    /// W-13 resident audio badge actions.
    pub audio_badge_events: Vec<AudioBadgeAction>,
    /// Tap on the W-14 resident transfer badge (opens Files Tasks tab).
    pub transfer_badge_tap: bool,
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
    pub zoom: f32,
    pub smart_gestures: bool,
    pub two_finger_right: bool,
    pub haptics: bool,
    pub trackpad_sensitivity: f32,
    pub trackpad_natural_scroll: bool,
    pub trackpad_accel: u8,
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
            return Some(crate::i18n::viewer::viewer_t(crate::i18n::lang()).no_shared_control);
        }
        self.held_by.as_deref()
    }

    /// What the bar says about the token, in one word.
    fn word(&self) -> &'static str {
        match self.state {
            ControlState::Holding if self.holding() => {
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).word_controlling
            }
            ControlState::Asking => crate::i18n::viewer::viewer_t(crate::i18n::lang()).word_asking,
            _ => crate::i18n::viewer::viewer_t(crate::i18n::lang()).word_watching,
        }
    }

    /// Control label kept in sync with the four-state capsule when present so a
    /// refusal or denied capability never masquerades as plain "观看中".
    fn word_for(&self, capsule: Option<&CapsuleView>, lang_en: bool) -> String {
        if let Some(cv) = capsule {
            match cv.kind {
                CapsuleKind::Controlling => {
                    return (if lang_en {
                        "Controlling"
                    } else {
                        crate::i18n::viewer::viewer_t(crate::i18n::lang()).word_controlling
                    })
                    .to_owned();
                }
                CapsuleKind::Requesting => {
                    return (if cv.reason_code == Some("transport_recovering") {
                        if lang_en {
                            "Recovering…"
                        } else {
                            crate::i18n::viewer::viewer_t(crate::i18n::lang()).control_resuming
                        }
                    } else if lang_en {
                        "Requesting…"
                    } else {
                        crate::i18n::viewer::viewer_t(crate::i18n::lang()).word_asking
                    })
                    .to_owned();
                }
                CapsuleKind::Unavailable => {
                    return (if cv.reason_code == Some("capability_denied") {
                        if lang_en {
                            "No permission"
                        } else {
                            crate::i18n::files::t(crate::i18n::lang()).err_permission_denied
                        }
                    } else if cv.reason_code == Some("disconnected") {
                        if lang_en {
                            "Offline"
                        } else {
                            crate::i18n::viewer::viewer_t(crate::i18n::lang()).status_not_connected
                        }
                    } else if lang_en {
                        "Refused"
                    } else {
                        crate::i18n::viewer::viewer_t(crate::i18n::lang()).control_denied_short
                    })
                    .to_owned();
                }
                CapsuleKind::ViewOnly => {
                    return (if lang_en {
                        "View only"
                    } else {
                        crate::i18n::viewer::viewer_t(crate::i18n::lang()).view_only
                    })
                    .to_owned();
                }
            }
        }
        self.word().to_owned()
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
    extra_ui: &[Rect],
    touch_owners: &mut BTreeMap<u64, TouchOwner>,
    trackpad_active: bool,
) -> Vec<Action> {
    let outside_hud = |pos: Pos2| {
        !hud.contains(pos)
            && !blocked.is_some_and(|rect| rect.contains(pos))
            && !extra_ui.iter().any(|rect| rect.contains(pos))
    };
    let free_mouse = |pos: Pos2| picture.contains(pos) && outside_hud(pos);
    let now = std::time::Instant::now();
    let mut out = Vec::new();
    let mut events = events.iter().peekable();
    while let Some(event) = events.next() {
        match *event {
            Event::Touch { id, phase, pos, .. } => {
                // Always skip egui-winit's primary-pointer mirror, including the
                // displaced Cancel release appended by `TouchRouter`. Never let a
                // mirror fall into the physical mouse arms below.
                if matches!(phase, TouchPhase::Start | TouchPhase::Move) {
                    events.next_if(|e| matches!(e, Event::PointerMoved(p) if *p == pos));
                }
                if matches!(phase, TouchPhase::Start | TouchPhase::End) {
                    events.next_if(|e| {
                        matches!(e, Event::PointerButton { button: PointerButton::Primary, pressed, .. }
                            if *pressed == (phase == TouchPhase::Start))
                    });
                }
                if matches!(phase, TouchPhase::End) {
                    events.next_if(|e| matches!(e, Event::PointerGone));
                }
                if matches!(phase, TouchPhase::Cancel) {
                    events.next_if(|e| matches!(e, Event::PointerGone));
                    let release_at = crate::input_router::cancel_release_pos(pos);
                    if events
                        .next_if(|e| matches!(e, Event::PointerMoved(p) if *p == release_at))
                        .is_some()
                    {
                        events.next_if(|e| {
                            matches!(e, Event::PointerButton {
                                button: PointerButton::Primary,
                                pressed: false,
                                pos: p,
                                ..
                            } if *p == release_at)
                        });
                        events.next_if(|e| matches!(e, Event::PointerGone));
                    }
                }
                let local = (pos - picture.min).to_pos2();
                match phase {
                    TouchPhase::Start => {
                        let owner = if !area.contains(pos) || !outside_hud(pos) {
                            TouchOwner::UiHud
                        } else if mouse.held != 0 {
                            TouchOwner::LocalViewport
                        } else {
                            TouchOwner::Remote
                        };
                        touch_owners.insert(id.0, owner);
                        if owner == TouchOwner::Remote && gesture.mode() == gesture::Mode::Direct {
                            out.extend(gesture.down(id.0, local, picture.size(), now));
                        }
                    }
                    TouchPhase::Move => {
                        if touch_owners.get(&id.0) == Some(&TouchOwner::Remote)
                            && gesture.mode() == gesture::Mode::Direct
                        {
                            out.extend(gesture.moved(id.0, local, picture.size(), now));
                        }
                    }
                    TouchPhase::End => {
                        let owner = touch_owners.remove(&id.0);
                        if owner == Some(TouchOwner::Remote)
                            && gesture.mode() == gesture::Mode::Direct
                        {
                            out.extend(gesture.up(id.0, local, picture.size(), now));
                        }
                    }
                    TouchPhase::Cancel => {
                        let owner = touch_owners.remove(&id.0);
                        if owner == Some(TouchOwner::Remote)
                            && gesture.mode() == gesture::Mode::Direct
                        {
                            out.extend(gesture.cancel(id.0));
                        }
                    }
                }
            }
            Event::WindowFocused(false) => {
                mouse.release(&mut out);
                out.extend(gesture.release());
                touch_owners.clear();
                break;
            }
            Event::PointerMoved(pos) if holding => {
                mouse.at = Some(pos);
                if mouse.held != 0
                    || (free_mouse(pos)
                        && mouse.local == 0
                        && !gesture.active()
                        && !trackpad_active)
                {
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
                    if !free_mouse(pos) || gesture.active() || trackpad_active {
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
                if holding
                    && mouse.at.is_some_and(free_mouse)
                    && mouse.local == 0
                    && !gesture.active()
                    && !trackpad_active =>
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
    if gesture.mode() == gesture::Mode::Direct {
        out.extend(gesture.tick(now));
    }
    out
}

/// Per-pointer ownership decided at touch Start and kept until Up/Cancel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchOwner {
    Remote,
    UiHud,
    LocalViewport,
}

/// Per-session state shared with the system back handler.
#[derive(Default)]
pub struct ViewerState {
    sheet: Option<Sheet>,
    mouse: Mouse,
    touch_owners: BTreeMap<u64, TouchOwner>,
    holding_prev: bool,
    pub mouse_pad_open: bool,
    pub a11y_panel_open: bool,
    pad_left_held: bool,
    pub viewport: Viewport,
    screen_key: Option<i32>,
    aspect: f32,
    hint_until: Option<std::time::Instant>,
    hint_shown: bool,
}

impl ViewerState {
    pub fn release_mouse(&mut self, out: &mut Vec<Action>) {
        self.touch_owners.clear();
        self.mouse.release(out);
        if self.pad_left_held {
            out.push(Action::Button {
                button: gesture::LEFT,
                down: false,
            });
            self.pad_left_held = false;
        }
    }

    #[cfg(test)]
    pub fn touch_owner(&self, touch_id: u64) -> Option<TouchOwner> {
        self.touch_owners.get(&touch_id).copied()
    }

    pub fn sheet_open(&self) -> bool {
        self.sheet.is_some()
    }

    pub fn sync_screen(&mut self, screen_id: Option<i32>) {
        if self.screen_key != screen_id {
            self.screen_key = screen_id;
            self.viewport.reset();
        }
    }

    #[allow(dead_code)]
    pub fn trigger_zoom_hint(&mut self) {
        self.hint_shown = true;
        self.hint_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
    }

    fn note_zoom_change(&mut self, was_zoomed: bool) {
        if self.viewport.is_zoomed() && !was_zoomed && !self.hint_shown {
            self.hint_shown = true;
            self.hint_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
        }
    }

    pub fn has_open_sheet(&self) -> bool {
        self.sheet.is_some()
    }

    pub fn close_sheet(&mut self) {
        self.sheet = None;
    }

    #[cfg(test)]
    pub fn set_sheet_for_test(&mut self, sheet: Option<Sheet>) {
        self.sheet = sheet;
    }

    pub fn reset_zoom(&mut self) {
        self.viewport.reset();
        self.hint_until = None;
    }
}

/// Bottom-center pill shown while zoomed; tapping it restores the fitted view.
/// 48 dp touch height, kept inside the safe `area` bottom edge.
pub(crate) fn zoom_pill_rect(area: Rect) -> Rect {
    Rect::from_center_size(
        pos2(area.center().x, area.bottom() - 32.0),
        vec2(132.0, 48.0),
    )
}

pub const KEY_COLUMNS: usize = 3;

#[derive(Clone, Copy, Debug)]
struct CapsuleStrings {
    controlling_give_back: &'static str,
    view_only_request: &'static str,
    acquiring: &'static str,
    transport_recovering: &'static str,
    no_permission: &'static str,
    disconnected: &'static str,
    refused_prefix: &'static str,
    retry: &'static str,
    orientation_title: &'static str,
    orient_follow: &'static str,
    orient_landscape: &'static str,
    orient_portrait: &'static str,
}

fn capsule_strings(lang_en: bool) -> CapsuleStrings {
    if lang_en {
        CapsuleStrings {
            controlling_give_back: "Controlling · Give back",
            view_only_request: "View only · Request",
            acquiring: "Acquiring control…",
            transport_recovering: "Transport recovering…",
            no_permission: "No control permission",
            disconnected: "Offline · control unavailable",
            refused_prefix: "Control refused",
            retry: "Retry",
            orientation_title: "Screen orientation",
            orient_follow: "System",
            orient_landscape: "Landscape",
            orient_portrait: "Portrait",
        }
    } else {
        CapsuleStrings {
            controlling_give_back: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .control_tap_release,
            view_only_request: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .watch_tap_request_control,
            acquiring: crate::i18n::viewer::control_capsule_t(crate::i18n::lang())
                .acquiring_control,
            transport_recovering: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .stream_recovering,
            no_permission: crate::i18n::viewer::control_capsule_t(crate::i18n::lang())
                .no_control_permission,
            disconnected: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .not_connected_no_control,
            refused_prefix: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .control_request_denied,
            retry: crate::i18n::viewer::control_capsule_t(crate::i18n::lang()).retry_request,
            orientation_title: crate::i18n::viewer::viewer_t(crate::i18n::lang())
                .screen_orientation,
            orient_follow: crate::i18n::settings::settings_t(crate::i18n::lang()).theme_system,
            orient_landscape: crate::i18n::viewer::viewer_t(crate::i18n::lang()).lock_landscape,
            orient_portrait: crate::i18n::viewer::viewer_t(crate::i18n::lang()).lock_portrait,
        }
    }
}

/// Display text for a capsule; structured branching uses `kind`/`reason_code`
/// and tap handling uses `tap`, never this text.
pub(crate) fn capsule_label(view: &CapsuleView, lang_en: bool) -> String {
    let s = capsule_strings(lang_en);
    match view.kind {
        CapsuleKind::Controlling => s.controlling_give_back.to_owned(),
        CapsuleKind::ViewOnly => s.view_only_request.to_owned(),
        CapsuleKind::Requesting => {
            if view.reason_code == Some("transport_recovering") {
                s.transport_recovering.to_owned()
            } else {
                s.acquiring.to_owned()
            }
        }
        CapsuleKind::Unavailable => match view.reason_code {
            Some("capability_denied") => s.no_permission.to_owned(),
            Some("disconnected") => s.disconnected.to_owned(),
            Some("transport_recovering") => s.transport_recovering.to_owned(),
            _ if view.tap == CapsuleTapAction::RetryRequest => {
                let reason = view
                    .detail
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or(s.refused_prefix);
                format!("{reason} · {}", s.retry)
            }
            _ => s.refused_prefix.to_owned(),
        },
    }
}

fn capsule_overlay_id() -> egui::Id {
    egui::Id::new("yonder-viewer-control-capsule-overlay")
}

fn orientation_choice_id() -> egui::Id {
    egui::Id::new("yonder-viewer-orientation-choice")
}

/// Publish the current frame's capsule view to `picture` (same-pass temp data,
/// like `set_safe_top_margin`). `None` hides the capsule.
pub fn set_capsule_overlay(ctx: &egui::Context, view: Option<CapsuleView>) {
    ctx.data_mut(|d| d.insert_temp(capsule_overlay_id(), view));
}

fn capsule_overlay(ctx: &egui::Context) -> Option<CapsuleView> {
    ctx.data(|d| {
        d.get_temp::<Option<CapsuleView>>(capsule_overlay_id())
            .flatten()
    })
}

pub fn set_orientation_choice_for_ui(ctx: &egui::Context, choice: ViewerOrientationChoice) {
    ctx.data_mut(|d| d.insert_temp(orientation_choice_id(), choice));
}

fn orientation_choice_for_ui(ctx: &egui::Context) -> ViewerOrientationChoice {
    ctx.data(|d| {
        d.get_temp::<ViewerOrientationChoice>(orientation_choice_id())
            .unwrap_or_default()
    })
}

/// Picks a slot inside `hud.safe` for a 48dp-high capsule of `size` that never
/// intersects HUD chrome (`bar`/`rail`/`handle`/`sheet`/`readout`), the screen
/// mouse pad, the zoom pill or an already-placed capsule, keeping ≥8dp clearance
/// (4dp expansion on each side) where a free slot exists.
pub(crate) fn control_capsule_rect(
    hud: &Layout,
    pad: Option<Rect>,
    pill: Option<Rect>,
    size: Vec2,
) -> Rect {
    let safe = hud.safe;
    if !safe.is_positive() {
        return Rect::NOTHING;
    }
    let w = size.x.max(1.0).min(safe.width());
    let h = size.y.max(1.0).min(safe.height());
    let mut occupied: Vec<Rect> = hud.regions().collect();
    if let Some(p) = pad {
        occupied.push(p);
    }
    if let Some(p) = pill {
        occupied.push(p);
    }
    let occupied: Vec<Rect> = occupied
        .into_iter()
        .filter(|r| r.is_positive())
        .map(|r| r.expand(4.0))
        .collect();

    let pad_top = pad.filter(|p| p.is_positive()).map(|p| p.top());
    let y_above_pad = pad_top.map_or(safe.bottom() - h - 8.0, |pt| pt - 8.0 - h);
    let y_under_bar = hud.bar.map_or(safe.top() + 8.0, |b| b.bottom() + 8.0);
    let y_below_readout = hud
        .readout
        .map_or(y_under_bar, |r| (r.bottom() + 8.0).max(y_under_bar));
    let raw_cands = [
        pos2(safe.left() + 8.0, y_above_pad),
        pos2(safe.right() - w - 8.0, y_under_bar),
        pos2(safe.left() + 8.0, y_below_readout),
        pos2(safe.left() + 8.0, safe.bottom() - h - 8.0),
        pos2(safe.right() - w - 8.0, safe.bottom() - h - 8.0),
    ];
    let clamp_in_safe = |pos: Pos2| {
        let x = pos
            .x
            .clamp(safe.left(), (safe.right() - w).max(safe.left()));
        let y = pos.y.clamp(safe.top(), (safe.bottom() - h).max(safe.top()));
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    };
    for c in raw_cands {
        let rect = clamp_in_safe(c);
        if occupied.iter().all(|o| rect.intersect(*o).area() <= 0.0) {
            return rect;
        }
    }
    clamp_in_safe(raw_cands[0])
}

#[cfg(test)]
fn capsule_rect_id() -> egui::Id {
    egui::Id::new("yonder-viewer-last-capsule-rect")
}

/// Last painted capsule rect (test inspection).
#[cfg(test)]
pub fn last_capsule_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Rect>(capsule_rect_id()))
}

// ---------------- W-14 P4 accessibility actions panel ----------------

/// Input state supplied by the app before `picture()` runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct A11yPanelInput {
    pub can_remote_input: bool,
    pub keyboard_open: bool,
}

fn a11y_panel_input_id() -> egui::Id {
    egui::Id::new("yonder-a11y-panel-input")
}

fn a11y_panel_actions_id() -> egui::Id {
    egui::Id::new("yonder-a11y-panel-actions")
}

#[allow(dead_code)]
pub fn set_a11y_panel_input(ctx: &egui::Context, input: A11yPanelInput) {
    ctx.data_mut(|d| d.insert_temp(a11y_panel_input_id(), input));
}

fn a11y_panel_input(ctx: &egui::Context) -> A11yPanelInput {
    ctx.data(|d| {
        d.get_temp::<A11yPanelInput>(a11y_panel_input_id())
            .unwrap_or_default()
    })
}

fn push_a11y_panel_action(ctx: &egui::Context, action: crate::a11y_core::CustomAction) {
    ctx.data_mut(|d| {
        let mut q = d
            .get_temp::<Vec<crate::a11y_core::CustomAction>>(a11y_panel_actions_id())
            .unwrap_or_default();
        q.push(action);
        d.insert_temp(a11y_panel_actions_id(), q);
    });
}

#[allow(dead_code)]
pub fn take_a11y_panel_actions(ctx: &egui::Context) -> Vec<crate::a11y_core::CustomAction> {
    ctx.data_mut(|d| {
        let q = d
            .get_temp::<Vec<crate::a11y_core::CustomAction>>(a11y_panel_actions_id())
            .unwrap_or_default();
        if !q.is_empty() {
            d.insert_temp(
                a11y_panel_actions_id(),
                Vec::<crate::a11y_core::CustomAction>::new(),
            );
        }
        q
    })
}

/// Single source of truth for CustomAction labels (panel + static Java labels).
pub fn a11y_custom_action_label(
    lang: crate::i18n::Lang,
    action: crate::a11y_core::CustomAction,
    keyboard_open: bool,
) -> &'static str {
    let t = crate::i18n::viewer::a11y_t(lang);
    match action {
        crate::a11y_core::CustomAction::ZoomIn => t.zoom_in,
        crate::a11y_core::CustomAction::ZoomOut => t.zoom_out,
        crate::a11y_core::CustomAction::ZoomReset => t.reset_zoom,
        crate::a11y_core::CustomAction::LeftClick => t.remote_left_click,
        crate::a11y_core::CustomAction::RightClick => t.remote_right_click,
        crate::a11y_core::CustomAction::DoubleClick => t.remote_left_double_click,
        crate::a11y_core::CustomAction::Keyboard => {
            if keyboard_open {
                t.hide_keyboard
            } else {
                t.show_keyboard
            }
        }
        crate::a11y_core::CustomAction::Escape => t.press_esc,
        crate::a11y_core::CustomAction::Tab => t.press_tab,
        crate::a11y_core::CustomAction::PanLeft => t.pan_left,
        crate::a11y_core::CustomAction::PanRight => t.pan_right,
        crate::a11y_core::CustomAction::PanUp => t.pan_up,
        crate::a11y_core::CustomAction::PanDown => t.pan_down,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct A11yPanelRects {
    pub panel: Rect,
    pub close: Rect,
    pub buttons: Vec<Rect>,
    pub hint: Rect,
}

/// Compute non-overlapping 48dp+ button rectangles inside an anchored panel.
pub fn a11y_panel_geometry(safe: Rect, anchor_toggle: Rect, count: usize) -> A11yPanelRects {
    let pad = 10.0;
    let gap = 8.0;
    let header_h = 48.0;
    let btn_h = 48.0;
    let hint_h = 40.0;
    let cols = 3usize;
    let rows = count.div_ceil(cols).max(1);
    let width = (safe.width() - 16.0)
        .clamp(240.0, 376.0)
        .min(safe.width().max(240.0));
    let panel_h = pad + header_h + gap + rows as f32 * (btn_h + gap) + hint_h + pad;

    let below_y = anchor_toggle.bottom() + gap;
    let above_y = anchor_toggle.top() - gap - panel_h;
    let x_prefer = anchor_toggle.center().x - width / 2.0;
    let y0 = if below_y + panel_h <= safe.bottom() {
        below_y
    } else if above_y >= safe.top() {
        above_y
    } else {
        (safe.center().y - panel_h / 2.0).max(safe.top() + 4.0)
    };
    let max_x = (safe.right() - width - 4.0).max(safe.left());
    let min_x = safe.left().min(max_x);
    let px = x_prefer.clamp(min_x, max_x.max(min_x));
    let py = y0.clamp(safe.top(), (safe.bottom() - panel_h).max(safe.top()));
    let panel = Rect::from_min_size(pos2(px, py), vec2(width, panel_h));

    let close = Rect::from_min_size(
        pos2(panel.right() - pad - 64.0, panel.top() + pad),
        vec2(64.0, header_h),
    );
    let inner_w = panel.width() - 2.0 * pad;
    let bw = (inner_w - (cols as f32 - 1.0) * gap) / cols as f32;
    let by0 = panel.top() + pad + header_h + gap;
    let mut buttons = Vec::with_capacity(count);
    for i in 0..count {
        let col = (i % cols) as f32;
        let row = (i / cols) as f32;
        buttons.push(Rect::from_min_size(
            pos2(
                panel.left() + pad + col * (bw + gap),
                by0 + row * (btn_h + gap),
            ),
            vec2(bw, btn_h),
        ));
    }
    let hint = Rect::from_min_size(
        pos2(panel.left() + pad, by0 + rows as f32 * (btn_h + gap)),
        vec2(inner_w.max(0.0), hint_h),
    );
    A11yPanelRects {
        panel,
        close,
        buttons,
        hint,
    }
}

/// Find a 48dp-tall toggle pill position inside `safe` avoiding existing HUD rects.
pub fn a11y_toggle_rect(safe: Rect, avoid: &[Rect]) -> Rect {
    let w = 128.0_f32.min(safe.width().max(48.0));
    let h = 48.0;
    let mut candidates = Vec::new();
    for step in 0..8 {
        let off = 10.0 + step as f32 * 56.0;
        candidates.push(pos2(safe.right() - w - 10.0, safe.bottom() - h - off));
        candidates.push(pos2(safe.left() + 10.0, safe.bottom() - h - off));
    }
    candidates.push(pos2(safe.right() - w - 10.0, safe.top() + 10.0));
    candidates.push(pos2(safe.left() + 10.0, safe.top() + 10.0));
    for p in candidates {
        let r = Rect::from_min_size(
            pos2(
                p.x.clamp(safe.left(), (safe.right() - w).max(safe.left())),
                p.y.clamp(safe.top(), (safe.bottom() - h).max(safe.top())),
            ),
            vec2(w, h),
        );
        let clash = avoid.iter().any(|av| r.intersects(av.expand(4.0)));
        if !clash {
            return r;
        }
    }
    Rect::from_min_size(
        pos2(safe.left() + 10.0, safe.bottom() - h - 10.0),
        vec2(w, h),
    )
}

fn paint_a11y_controls(
    ui: &mut egui::Ui,
    open: &mut bool,
    toggle_r: Rect,
    geom: &A11yPanelRects,
    input: &A11yPanelInput,
    zoomed: bool,
) {
    use crate::a11y_core::CustomAction;
    let lang = crate::i18n::lang();
    let at = crate::i18n::viewer::a11y_t(lang);
    if !*open {
        let resp = ui.interact(
            toggle_r,
            egui::Id::new("viewer-a11y-panel-toggle"),
            Sense::click(),
        );
        let resp = crate::ui::controls::annotate(
            resp,
            at.panel_title,
            crate::a11y_core::A11yRole::Button,
            None,
            false,
        );
        let pal = pal();
        ui.painter().rect_filled(toggle_r, 10.0, pal.wash);
        ui.painter().rect_stroke(
            toggle_r,
            10.0,
            Stroke::new(1.5, pal.accent_light),
            StrokeKind::Inside,
        );
        ui.painter().text(
            toggle_r.center(),
            Align2::CENTER_CENTER,
            at.panel_title,
            FontId::proportional(13.0),
            pal.text,
        );
        if resp.clicked() {
            *open = true;
            ui.ctx().request_repaint();
        }
        return;
    }

    let pal = pal();
    ui.painter().rect_filled(geom.panel, 12.0, pal.surface);
    ui.painter().rect_stroke(
        geom.panel,
        12.0,
        Stroke::new(1.5, pal.border_focus),
        StrokeKind::Inside,
    );
    let title_w = (geom.close.left() - geom.panel.left() - 28.0).max(24.0);
    let mut tjob = egui::text::LayoutJob::simple_singleline(
        at.panel_title.to_owned(),
        FontId::proportional(SMALL),
        pal.text,
    );
    tjob.wrap = egui::text::TextWrapping::truncate_at_width(title_w);
    let tgal = ui.painter().layout_job(tjob);
    ui.painter().with_clip_rect(geom.panel.shrink(6.0)).galley(
        pos2(
            geom.panel.left() + 12.0,
            geom.panel.top() + 10.0 + (geom.close.height() - tgal.size().y) / 2.0,
        ),
        tgal,
        pal.text,
    );

    let close_label = crate::i18n::sysmsg::sys_t(lang).close_label;
    let close_resp = ui.interact(
        geom.close,
        egui::Id::new("viewer-a11y-panel-close"),
        Sense::click(),
    );
    let close_resp = crate::ui::controls::annotate(
        close_resp,
        close_label,
        crate::a11y_core::A11yRole::Button,
        None,
        false,
    );
    ui.painter().rect_filled(geom.close, 8.0, pal.wash);
    ui.painter().text(
        geom.close.center(),
        Align2::CENTER_CENTER,
        close_label,
        FontId::proportional(SMALL),
        pal.text,
    );
    if close_resp.clicked() {
        *open = false;
        ui.ctx().request_repaint();
        return;
    }

    let actions = CustomAction::ALL;
    for (i, action) in actions.iter().copied().enumerate() {
        let Some(&r) = geom.buttons.get(i) else { break };
        let label = a11y_custom_action_label(lang, action, input.keyboard_open);
        let enabled = a11y_panel_button_enabled(action, input.can_remote_input, zoomed);
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let id = egui::Id::new(("viewer-a11y-panel-btn", action as u8));
        let resp = ui.interact(r, id, sense);
        let resp = crate::ui::controls::annotate(
            resp,
            label,
            crate::a11y_core::A11yRole::Button,
            None,
            false,
        );
        let bg = if !enabled {
            pal.wash
        } else if resp.hovered() {
            pal.hover
        } else {
            pal.wash
        };
        ui.painter().rect_filled(r, 8.0, bg);
        ui.painter()
            .rect_stroke(r, 8.0, Stroke::new(1.0, pal.line), StrokeKind::Inside);
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            FontId::proportional(SMALL),
            if enabled { pal.text } else { pal.disabled },
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((r.width() - 10.0).max(8.0));
        let gal = ui.painter().layout_job(job);
        ui.painter().with_clip_rect(r.shrink(2.0)).galley(
            pos2(
                r.center().x - gal.size().x / 2.0,
                r.center().y - gal.size().y / 2.0,
            ),
            gal,
            if enabled { pal.text } else { pal.disabled },
        );
        if enabled && resp.clicked() {
            push_a11y_panel_action(ui.ctx(), action);
            ui.ctx().request_repaint();
        }
    }

    let hint_text = if input.can_remote_input {
        at.view_only_local_zoom_hint
    } else {
        at.control_required_hint
    };
    let mut hjob = egui::text::LayoutJob::simple_singleline(
        hint_text.to_owned(),
        FontId::proportional(12.0),
        pal.muted,
    );
    hjob.wrap.max_width = geom.hint.width().max(16.0);
    hjob.wrap.max_rows = 2;
    let hgal = ui.painter().layout_job(hjob);
    ui.painter().with_clip_rect(geom.hint).galley(
        pos2(geom.hint.left(), geom.hint.top() + 4.0),
        hgal,
        pal.muted,
    );
}

/// Availability gate for panel buttons (mirrors `custom_action_availability` in `src/a11y.rs`).
pub fn a11y_panel_button_enabled(
    action: crate::a11y_core::CustomAction,
    can_remote_input: bool,
    zoomed: bool,
) -> bool {
    use crate::a11y_core::CustomAction as A;
    match action {
        A::ZoomIn | A::ZoomOut | A::ZoomReset | A::Keyboard => true,
        A::PanLeft | A::PanRight | A::PanUp | A::PanDown => zoomed,
        A::LeftClick | A::RightClick | A::DoubleClick | A::Escape | A::Tab => can_remote_input,
    }
}

fn paint_control_capsule(ui: &mut egui::Ui, rect: Rect, view: &CapsuleView, lang_en: bool) -> bool {
    #[cfg(test)]
    ui.ctx()
        .data_mut(|d| d.insert_temp(capsule_rect_id(), rect));
    let label = capsule_label(view, lang_en);
    let response = ui.interact(rect, ui.id().with("viewer-control-capsule"), Sense::click());
    let a11y_label = label.clone();
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            a11y_label.clone(),
        )
    });
    if ui.is_rect_visible(rect) {
        let accent = match view.kind {
            CapsuleKind::Controlling => pal().green,
            CapsuleKind::ViewOnly => pal().accent_light,
            CapsuleKind::Requesting => pal().amber,
            CapsuleKind::Unavailable => pal().red,
        };
        ui.painter().rect_filled(rect, 10.0, pal().wash);

        ui.painter()
            .rect_stroke(rect, 10.0, Stroke::new(1.2, accent), StrokeKind::Inside);
        ui.painter()
            .circle_filled(pos2(rect.left() + 14.0, rect.center().y), 3.5, accent);
        let text_clip = Rect::from_min_max(
            pos2(rect.left() + 24.0, rect.top() + 2.0),
            pos2(
                (rect.right() - 8.0).max(rect.left() + 25.0),
                rect.bottom() - 2.0,
            ),
        );
        let p = ui.painter().with_clip_rect(text_clip);
        let mut job =
            egui::text::LayoutJob::simple_singleline(label, FontId::proportional(12.5), pal().text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_clip.width());
        let galley = p.layout_job(job);
        p.galley(
            pos2(rect.left() + 24.0, rect.center().y - galley.size().y * 0.5),
            galley,
            pal().text,
        );
    }
    let response = crate::ui::controls::annotate(
        response,
        &a11y_label,
        crate::a11y_core::A11yRole::Button,
        None,
        view.kind == CapsuleKind::Controlling,
    );
    response.clicked()
}

/// The sheet's content height, so the layout can keep it on screen: one
/// caption per section, one row per row of chips, and the gaps between.
fn sheet_height(sheet: Sheet, view: &Picture<'_>) -> f32 {
    match sheet {
        Sheet::Operations => {
            let sections = panels::operations(view.control.holding());
            // Orientation section (caption + 48dp row), placed first.
            let mut height = layout::CAPTION + layout::GAP + 48.0 + layout::GAP;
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
            // A heading, then the four modifiers and eleven keys, three to a row.
            let rows =
                (keys::MODIFIERS.len() + keys::bar_chips().len()).div_ceil(KEY_COLUMNS) as f32;
            layout::CAPTION + layout::GAP + rows * (layout::ROW + layout::GAP)
        }
    }
}

/// The viewer's picture, its controls and the sheet they open.
///
/// `tapped` says a tap landed on the picture and the controls should toggle:
/// a viewer who wants a clean picture should not have to wait the countdown
/// out. `gesture` is the fingers on the picture while the token is held.
fn apply_local_events(
    ops: Vec<LocalEvent>,
    viewport: &mut Viewport,
    pre_full: Rect,
    area: Rect,
    size: Vec2,
    action: &mut ViewerAction,
) {
    for op in ops {
        match op {
            LocalEvent::Pinch { from, to, factor } => viewport.pinch(
                pre_full.min + from.to_vec2(),
                pre_full.min + to.to_vec2(),
                factor,
                area,
                size,
            ),
            LocalEvent::Pan { delta } => viewport.pan_by(delta, area, size),
            LocalEvent::SmartZoom { pivot } => {
                viewport.smart_zoom(pre_full.min + pivot.to_vec2(), area, size)
            }
            LocalEvent::ToggleKeyboard => action.keyboard = true,
        }
    }
}

/// Public egui id salt for the collapsible on-screen mouse-button widget.
pub const MOUSE_PAD_ID_SALT: &str = "viewer-mouse-pad";

/// Id of the collapsed toggle button (`mouse_pad_id().with(label)` for pad keys).
pub fn mouse_pad_id() -> egui::Id {
    egui::Id::new(MOUSE_PAD_ID_SALT)
}

/// Bounding box of the mouse-pad widget: excluded from remote canvas touch even
/// while the 4s HUD auto-hide countdown runs.
pub fn mouse_pad_bounds(area: Rect, open: bool) -> Rect {
    let (size, y_off) = if open {
        (vec2(176.0, 120.0), 132.0)
    } else {
        (vec2(56.0, 48.0), 58.0)
    };
    let top = (area.bottom() - y_off).max(area.top() + 4.0);
    Rect::from_min_size(pos2(area.left() + 10.0, top), size)
}

fn pad_button(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    label: &str,
    picked: bool,
    enabled: bool,
) -> bool {
    let response = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, picked, label)
    });
    let response = crate::ui::controls::annotate(
        response,
        label,
        crate::a11y_core::A11yRole::Button,
        None,
        picked,
    );
    let fill = if picked {
        pal().selection
    } else if response.hovered() && enabled {
        pal().hover
    } else {
        pal().surface
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, if picked { pal().accent } else { pal().line }),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(SMALL),
        if enabled { pal().text } else { pal().muted },
    );
    enabled && response.clicked()
}

fn draw_mouse_pad(
    ui: &mut egui::Ui,
    area: Rect,
    state: &mut ViewerState,
    holding: bool,
    action: &mut ViewerAction,
    send: &mut dyn FnMut(&[Action]),
) {
    let click_pair = |b: u32| {
        [
            Action::Button {
                button: b,
                down: true,
            },
            Action::Button {
                button: b,
                down: false,
            },
        ]
    };
    if !state.mouse_pad_open {
        let rect = mouse_pad_bounds(area, false);
        if pad_button(
            ui,
            rect,
            mouse_pad_id(),
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).mouse_buttons_title,
            false,
            true,
        ) {
            state.mouse_pad_open = true;
            action.interacting = true;
            ui.ctx().request_repaint();
        }
        return;
    }
    let bounds = mouse_pad_bounds(area, true);
    ui.painter().rect_filled(
        bounds,
        10.0,
        Color32::from_rgba_unmultiplied(19, 25, 35, 240),
    );
    ui.painter().rect_stroke(
        bounds,
        10.0,
        Stroke::new(1.0, pal().accent),
        StrokeKind::Inside,
    );
    let origin = bounds.min + vec2(6.0, 6.0);
    let cell = |col: f32, row: f32| {
        Rect::from_min_size(origin + vec2(col * 56.0, row * 54.0), vec2(52.0, 48.0))
    };
    #[derive(Clone, Copy)]
    enum PadMouseKind {
        Left,
        Hold,
        Right,
        Middle,
        Collapse,
    }
    let entries = [
        (
            PadMouseKind::Left,
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).mouse_left,
            cell(0.0, 0.0),
            false,
            holding,
        ),
        (
            PadMouseKind::Hold,
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).mouse_hold,
            cell(1.0, 0.0),
            state.pad_left_held,
            holding || state.pad_left_held,
        ),
        (
            PadMouseKind::Right,
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).key_context_menu,
            cell(2.0, 0.0),
            false,
            holding,
        ),
        (
            PadMouseKind::Middle,
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).mouse_middle,
            cell(0.0, 1.0),
            false,
            holding,
        ),
        (
            PadMouseKind::Collapse,
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).collapse,
            cell(1.0, 1.0),
            false,
            true,
        ),
    ];
    for (kind, label, rect, picked, enabled) in entries {
        if !pad_button(ui, rect, mouse_pad_id().with(label), label, picked, enabled) {
            continue;
        }
        action.interacting = true;
        ui.ctx().request_repaint();
        match kind {
            PadMouseKind::Left => send(&click_pair(gesture::LEFT)),
            PadMouseKind::Right => send(&click_pair(gesture::RIGHT)),
            PadMouseKind::Middle => send(&click_pair(16)),
            PadMouseKind::Hold => {
                let mut one = Vec::new();
                if state.pad_left_held {
                    state.pad_left_held = false;
                    one.push(Action::Button {
                        button: gesture::LEFT,
                        down: false,
                    });
                } else {
                    state.pad_left_held = true;
                    one.push(Action::Button {
                        button: gesture::LEFT,
                        down: true,
                    });
                }
                send(&one);
            }
            PadMouseKind::Collapse => {
                if state.pad_left_held {
                    state.pad_left_held = false;
                    send(&[Action::Button {
                        button: gesture::LEFT,
                        down: false,
                    }]);
                }
                state.mouse_pad_open = false;
            }
        }
    }
}

/// The viewer's picture, its controls and the sheet they open.
pub fn picture(
    ui: &mut egui::Ui,
    state: &mut ViewerState,
    view: Picture<'_>,
    action: &mut ViewerAction,
    tapped: &mut bool,
    gesture: Option<&mut Gesture>,
    trackpad: Option<&mut Trackpad>,
    raw_touches: &[trackpad::RawTouch],
    send: &mut dyn FnMut(&[gesture::Action]),
) {
    let sheet_at_entry = state.sheet;
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, Color32::BLACK);
    if !area.is_positive() {
        return;
    }
    let background = ui.allocate_rect(area, Sense::click());
    let holding = view.control.holding();
    let is_trackpad = view.control.mode == gesture::Mode::Trackpad;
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
            &[
                (
                    Icon::ArrowLeft,
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).back,
                ),
                (
                    Icon::Collapse,
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).collapse,
                ),
            ]
        } else {
            &[
                (
                    Icon::ArrowLeft,
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).back,
                ),
                (
                    Icon::Refresh,
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).reconnect,
                ),
                (
                    Icon::Collapse,
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).collapse,
                ),
            ]
        }
    } else if holding {
        &[
            (
                Icon::Sliders,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).operations,
            ),
            (
                Icon::Keyboard,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).keyboard,
            ),
            (
                Icon::Shortcuts,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).shortcuts,
            ),
            (
                Icon::Collapse,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).collapse,
            ),
        ]
    } else {
        &[
            (
                Icon::Sliders,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).operations,
            ),
            (
                Icon::Collapse,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).collapse,
            ),
        ]
    };
    let count = if view.chrome { tools.len() } else { 0 };
    let height = state.sheet.map_or(0.0, |sheet| sheet_height(sheet, &view));
    // One unified safe rect (already in points): top from status/cutout, bottom
    // from W-09 bottom_chrome_margin + remote-bar strip refinement, sides from
    // gesture bands + bars/cutout. Layout places chrome directly inside it.
    let (bm, lg, rg) = crate::native_fields::hud_margins(ui.ctx());
    let top_pt = layout::safe_top_margin(ui.ctx());
    let hud_safe = layout::viewer_hud_safe_rect(area, top_pt, bm, lg, rg);
    let mut hud = Layout::new_in_safe_area(
        layout::Input {
            area,
            size: view.size,
            chrome: view.chrome,
            tools: count,
            sheet: state.sheet,
            sheet_height: height,
        },
        hud_safe,
    );
    let texture = view
        .texture
        .filter(|_| view.size.x > 0.0 && view.size.y > 0.0);
    let mut gesture = gesture;
    let mut trackpad = trackpad;
    if view.chrome {
        hud.readout = readout(ui, &hud, &view, false);
    }

    if !is_trackpad {
        state.mouse_pad_open = false;
        if state.pad_left_held {
            state.pad_left_held = false;
            send(&[Action::Button {
                button: gesture::LEFT,
                down: false,
            }]);
        }
    }

    let pre_full = state.viewport.full_rect(area, view.size);
    let focused = ui.input(|i| i.focused);
    let can_drive = texture.is_some() && focused && state.sheet.is_none();
    let pad_rect = if is_trackpad && texture.is_some() && state.sheet.is_none() {
        Some(mouse_pad_bounds(hud_safe, state.mouse_pad_open))
    } else {
        None
    };
    let pad_slice: Vec<Rect> = pad_rect.into_iter().collect();
    let pill_rect = if state.viewport.is_zoomed() && texture.is_some() && gesture.is_some() {
        Some(zoom_pill_rect(hud_safe))
    } else {
        None
    };
    // Resident control capsule: registered in `hud` BEFORE `ui_rects` and `drive`
    // so `hud.regions()`/`contains()` exclude it from remote touches and clicks.
    let capsule_overlay_view = capsule_overlay(ui.ctx());
    let capsule_lang_en = crate::native_fields::lang_en(ui.ctx());
    let mut control_capsule_draw_rect: Option<Rect> = None;
    if let Some(cv) = capsule_overlay_view.as_ref() {
        let label = capsule_label(cv, capsule_lang_en);
        let text_w = ui
            .painter()
            .layout_no_wrap(label, FontId::proportional(12.5), pal().text)
            .size()
            .x;
        let max_w = (hud.safe.width() - 8.0).max(48.0);
        let width = (text_w + 40.0).clamp(132.0, 280.0).min(max_w);
        let cr = control_capsule_rect(&hud, pad_rect, pill_rect, vec2(width, 48.0));
        hud.add_capsule(cr);
        control_capsule_draw_rect = Some(cr);
    }
    // W-12 resident clipboard card/capsule and notice stack: register rects into
    // `hud.capsules` BEFORE `ui_rects` and `drive()` so touches never reach remote.
    let w12_block_extra = crate::native_fields::all_touch_block_rects(ui.ctx());
    // W-13 resident audio badges: registered in `hud.capsules` before `ui_rects`,
    // `drive()` and W-12 cards so touches never pass through and cards avoid them.
    #[cfg(test)]
    {
        let mut avoid: Vec<Rect> = hud.regions().collect();
        avoid.extend(pill_rect);
        avoid.extend(pad_rect);
        avoid.extend(w12_block_extra.iter().copied());
        ui.ctx().data_mut(|d| {
            d.insert_temp(w13_badge_rects_id(), Vec::<Rect>::new());
            d.insert_temp(w13_avoid_rects_id(), avoid);
        });
    }
    let w13_audio_items = viewer_audio_badges(&audio_badges_input(ui.ctx()));
    let w13_audio_rects = viewer_audio_badge_rects(
        &hud,
        pad_rect,
        pill_rect,
        &w12_block_extra,
        &w13_audio_items,
    );
    for r in &w13_audio_rects {
        hud.add_capsule(*r);
    }
    let w12_clip_model = crate::ui::notices_ui::clipboard_overlay_model(ui.ctx());
    let w12_clip_rect = w12_clip_model.as_ref().map(|m| {
        crate::ui::notices_ui::clipboard_overlay_rect(
            &hud,
            pad_rect,
            pill_rect,
            &w12_block_extra,
            m,
        )
    });
    if let Some(r) = w12_clip_rect {
        hud.add_capsule(r);
    }
    let w12_notice_items = crate::ui::notices_ui::notice_overlay_items(ui.ctx());
    let w12_notice_rects = crate::ui::notices_ui::viewer_notice_rects(
        &hud,
        pad_rect,
        pill_rect,
        &w12_block_extra,
        &w12_notice_items,
    );
    for r in &w12_notice_rects {
        hud.add_capsule(*r);
    }
    // W-14 resident transfer badge: computed AFTER all existing overlays so it
    // avoids every one of them, then registered in `hud.capsules` BEFORE `ui_rects`
    // and `drive()` so touches never pass through to remote.
    let w14_transfer_input = transfer_badge_input(ui.ctx());
    let w14_transfer_label = transfer_badge_label(&w14_transfer_input);
    let w14_transfer_rect = viewer_transfer_badge_rect(
        &hud,
        pad_rect,
        pill_rect,
        &w12_block_extra,
        &w14_transfer_input,
    );
    if let Some(r) = w14_transfer_rect {
        hud.add_capsule(r);
    }
    let a11y_p_input = a11y_panel_input(ui.ctx());
    let mut a11y_avoid: Vec<Rect> = hud.regions().collect();
    a11y_avoid.extend(pill_rect);
    a11y_avoid.extend(pad_rect);
    a11y_avoid.extend(w12_block_extra.iter().copied());
    a11y_avoid.extend(w13_audio_rects.iter().copied());
    a11y_avoid.extend(w12_clip_rect);
    a11y_avoid.extend(w12_notice_rects.iter().copied());
    a11y_avoid.extend(w14_transfer_rect);
    a11y_avoid.extend(control_capsule_draw_rect);
    let a11y_toggle_r = a11y_toggle_rect(hud.safe, &a11y_avoid);
    let a11y_geom = a11y_panel_geometry(
        hud.safe,
        a11y_toggle_r,
        crate::a11y_core::CustomAction::ALL.len(),
    );
    hud.add_capsule(a11y_toggle_r);
    if state.a11y_panel_open {
        hud.add_capsule(a11y_geom.panel);
    }
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        let mut avoid = d
            .get_temp::<Vec<Rect>>(w13_avoid_rects_id())
            .unwrap_or_default();
        avoid.extend(w12_clip_rect);
        avoid.extend(w12_notice_rects.iter().copied());
        d.insert_temp(w13_avoid_rects_id(), avoid);
    });
    // Native bar bounds + egui status strip + native field rects: never reach remote.
    let block_extra = crate::native_fields::all_touch_block_rects(ui.ctx());
    let mut drive_extra: Vec<Rect> = pad_slice.clone();
    drive_extra.extend(block_extra.iter().copied());
    let mut ui_rects: Vec<Rect> = hud.regions().collect();
    ui_rects.extend(pill_rect);
    ui_rects.extend(pad_rect);
    ui_rects.extend(block_extra);

    let mut out = Vec::new();
    let mut touch_acted = false;
    let mut trackpad_active_now = false;
    let mut tp_sent_remote = false;
    let cursor_before_g = gesture.as_deref().map(|g| g.cursor());
    let mut had_local = false;
    let was_zoomed_before = state.viewport.is_zoomed();

    if let Some(g) = gesture.as_deref_mut() {
        out.extend(g.set_mode(view.control.mode));
        out.extend(g.set_holding(holding));
        g.set_zoomed(state.viewport.is_zoomed());
        g.set_gesture_options(view.smart_gestures, view.two_finger_right, view.haptics);
        let trackpad_busy = trackpad.as_deref().is_some_and(|tp| tp.active());
        if can_drive {
            out.extend(ui.input(|i| {
                drive(
                    &i.events,
                    g,
                    &mut state.mouse,
                    area,
                    pre_full,
                    holding,
                    &hud,
                    pill_rect,
                    &drive_extra,
                    &mut state.touch_owners,
                    trackpad_busy,
                )
            }));
        } else {
            out.extend(g.release());
            state.release_mouse(&mut out);
        }
        if !holding {
            state.mouse.release(&mut out);
            if state.holding_prev {
                state.release_mouse(&mut out);
            }
        }
        state.holding_prev = holding;
    }

    if is_trackpad {
        if let Some(tp) = trackpad.as_deref_mut() {
            tp.set_config(trackpad::TrackpadConfig {
                sensitivity: view.trackpad_sensitivity,
                accel: trackpad::AccelCurve::of(view.trackpad_accel),
                natural_scroll: view.trackpad_natural_scroll,
                two_finger_right: view.two_finger_right,
                haptics: view.haptics,
            });
            tp.set_latched(view.latched);
            out.extend(tp.set_holding(holding));
            // External physical mouse moved `g.cursor` in `drive`: re-anchor estimate.
            if let (Some(g), Some(before)) = (gesture.as_deref(), cursor_before_g)
                && g.cursor() != before
            {
                tp.set_cursor(g.cursor());
            }
            let now = std::time::Instant::now();
            if can_drive {
                let geom = trackpad::Geom {
                    area,
                    picture: pre_full,
                    ui_rects: ui_rects.clone(),
                    ppp: ui.ctx().pixels_per_point(),
                };
                let before_len = out.len();
                out.extend(tp.feed(raw_touches, now, &geom));
                tp_sent_remote = out.len() > before_len;
            } else {
                out.extend(tp.release());
            }
            out.extend(tp.tick(now));
            let ops = tp.take_local();
            had_local |= !ops.is_empty();
            apply_local_events(ops, &mut state.viewport, pre_full, area, view.size, action);
            for h in tp.take_haptics() {
                action.haptic_events.push(h);
            }
            if tp.take_latch_consumed() {
                action.consumed_latch = true;
            }
            if let Some(g) = gesture.as_deref_mut() {
                g.set_cursor(tp.cursor());
            }
            if holding && state.viewport.is_zoomed() {
                state.viewport.keep_in_view(tp.cursor(), area, view.size);
            }
            touch_acted |=
                tp.acted() || tp.multi_touched() || (holding && (tp.active() || tp_sent_remote));
            trackpad_active_now = tp.active();
            if let Some(delay) = tp.next_repaint_in(now) {
                ui.ctx().request_repaint_after(delay);
            }
            if !tp.rings().is_empty() {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(32));
            }
        }
    }

    // Direct local ops (take after trackpad too, never mixed in Trackpad mode).
    if let Some(g) = gesture.as_deref_mut() {
        if !is_trackpad {
            let ops = g.take_local();
            had_local |= !ops.is_empty();
            apply_local_events(ops, &mut state.viewport, pre_full, area, view.size, action);
        }
        for h in g.take_haptics() {
            action.haptic_events.push(h);
        }
        if !is_trackpad {
            let now = std::time::Instant::now();
            if let Some(delay) = g.next_repaint_in(now) {
                ui.ctx().request_repaint_after(delay);
            }
            touch_acted |=
                g.acted() || g.multi_touched() || (holding && !out.is_empty()) || g.active();
        }
    }

    if let Some(texture) = texture {
        if let Some((vis, uv)) = state.viewport.draw_quad(area, view.size) {
            ui.painter().image(texture.id(), vis, uv, Color32::WHITE);
        }
        if is_trackpad && let Some(tp) = trackpad.as_deref() {
            for (pos, alpha) in tp.rings() {
                if alpha <= 0.01 {
                    continue;
                }
                ui.painter().circle_filled(
                    pos,
                    13.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, (alpha * 120.0) as u8),
                );
                ui.painter().circle_stroke(
                    pos,
                    13.0,
                    Stroke::new(
                        1.5,
                        Color32::from_rgba_unmultiplied(
                            130,
                            230,
                            220,
                            ((alpha / 0.38) * 210.0).min(255.0) as u8,
                        ),
                    ),
                );
            }
        }
    } else {
        let message = if !view.status.is_empty() {
            view.status
        } else if view.connecting {
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).connecting_dots
        } else {
            crate::i18n::viewer::viewer_t(crate::i18n::lang()).waiting_remote_picture
        };
        let galley = ui.painter().layout(
            message.to_owned(),
            FontId::proportional(theme::BODY),
            pal().text,
            area.width() * 0.7,
        );
        let origin = area.center() - galley.size() * 0.5;
        ui.painter().galley(origin, galley, pal().text);
        if view.connecting {
            let rect =
                Rect::from_center_size(pos2(area.center().x, origin.y - 24.0), Vec2::splat(26.0));
            ui.put(rect, egui::Spinner::new().color(pal().accent));
        }
    }

    state.note_zoom_change(was_zoomed_before);
    if had_local {
        ui.ctx().request_repaint();
    }
    if !out.is_empty() {
        send(&out);
    }

    let opened = state.sheet;
    if view.chrome {
        hud.readout = readout(ui, &hud, &view, true);
        if let Some(bar) = hud.bar {
            bar_tools(ui, bar, hud.back, &view, action);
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
                    Icon::ArrowLeft => action.back = true,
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
            if tool(
                ui,
                handle,
                Icon::Expand,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).expand_tools,
                false,
                false,
            ) {
                *tapped = true;
            }
        }
    }

    if let (Some(cv), Some(cr)) = (capsule_overlay_view.as_ref(), control_capsule_draw_rect)
        && paint_control_capsule(ui, cr, cv, capsule_lang_en)
    {
        action.capsule_tap = Some(cv.tap);
        action.interacting = true;
    }
    for (it, r) in w13_audio_items.iter().zip(w13_audio_rects.iter()) {
        if paint_audio_badge(ui, *r, it) {
            action.audio_badge_events.push(it.action);
            action.interacting = true;
        }
    }
    if let (Some(m), Some(r)) = (w12_clip_model.as_ref(), w12_clip_rect) {
        let evs = crate::ui::notices_ui::paint_clipboard_overlay(ui, r, m);
        action.clipboard_events.extend(evs);
    }
    for (it, r) in w12_notice_items.iter().zip(w12_notice_rects.iter()) {
        let evs = crate::ui::notices_ui::paint_notice_card(ui, *r, it);
        action.notice_events.extend(evs);
    }
    if let Some(r) = w14_transfer_rect
        && paint_transfer_badge(ui, r, &w14_transfer_label)
    {
        action.transfer_badge_tap = true;
        action.interacting = true;
    }

    paint_a11y_controls(
        ui,
        &mut state.a11y_panel_open,
        a11y_toggle_r,
        &a11y_geom,
        &a11y_p_input,
        state.viewport.is_zoomed(),
    );
    if state.a11y_panel_open {
        action.interacting = true;
    }

    if let Some(preset) = action.zoom_preset.take() {
        let anchor = if is_trackpad {
            trackpad
                .as_deref()
                .map(|tp| state.viewport.to_screen(tp.cursor(), area, view.size))
                .unwrap_or(area.center())
        } else {
            area.center()
        };
        state
            .viewport
            .set_zoom(preset.factor(), anchor, area, view.size);
        state.note_zoom_change(false);
        state.sheet = None;
        let mut rel = Vec::new();
        if let Some(g) = gesture.as_deref_mut() {
            rel.extend(g.release());
        }
        if let Some(tp) = trackpad.as_deref_mut() {
            rel.extend(tp.release());
        }
        state.release_mouse(&mut rel);
        if !rel.is_empty() {
            send(&rel);
        }
        ui.ctx().request_repaint();
    }

    if background.clicked()
        && let Some(pos) = background.interact_pointer_pos()
        && !hud.contains(pos)
        && !pill_rect.is_some_and(|r| r.contains(pos))
        && !pad_rect.is_some_and(|r| r.contains(pos))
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
        let mut rel = Vec::new();
        if let Some(g) = gesture.as_deref_mut() {
            rel.extend(g.release());
        }
        if let Some(tp) = trackpad.as_deref_mut() {
            rel.extend(tp.release());
        }
        state.release_mouse(&mut rel);
        if !rel.is_empty() {
            send(&rel);
        }
    }
    if interrupt || *tapped {
        state.sheet = None;
    }
    if sheet_at_entry != state.sheet {
        let mut rel = Vec::new();
        if let Some(g) = gesture.as_deref_mut() {
            rel.extend(g.release());
        }
        if let Some(tp) = trackpad.as_deref_mut() {
            rel.extend(tp.release());
        }
        state.release_mouse(&mut rel);
        if !rel.is_empty() {
            send(&rel);
        }
    }
    action.interacting = opened.is_some()
        || state.sheet.is_some()
        || trackpad_active_now
        || state.mouse_pad_open
        || state.pad_left_held
        || gesture.as_deref().is_some_and(|g| g.active())
        || ui.input(|i| {
            i.pointer.press_origin().is_some_and(|p| hud.contains(p))
                || (i.pointer.any_released()
                    && i.pointer.interact_pos().is_some_and(|p| hud.contains(p)))
        });

    if pad_rect.is_some() {
        draw_mouse_pad(ui, area, state, holding, action, send);
    }

    if opened != state.sheet || *tapped {
        ui.ctx().request_repaint();
    }

    if state.viewport.is_zoomed() && texture.is_some() && gesture.is_some() {
        let pill = pill_rect.unwrap_or_else(|| zoom_pill_rect(hud_safe));
        let response = ui.interact(pill, ui.id().with("viewer-zoom-reset"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).reset_zoom,
            )
        });
        ui.painter().rect(
            pill,
            18,
            pal().wash,
            Stroke::new(1.5, pal().border_focus),
            StrokeKind::Inside,
        );
        ui.painter().text(
            pill.center(),
            Align2::CENTER_CENTER,
            crate::i18n::viewer::fmt_reset_zoom_ratio(crate::i18n::lang(), state.viewport.zoom),
            FontId::proportional(SMALL),
            pal().accent_light,
        );
        if response.clicked() {
            state.viewport.reset();
            let mut rel = Vec::new();
            if let Some(g) = gesture.as_deref_mut() {
                rel.extend(g.release());
            }
            if let Some(tp) = trackpad.as_deref_mut() {
                rel.extend(tp.release());
            }
            state.release_mouse(&mut rel);
            if !rel.is_empty() {
                send(&rel);
            }
            state.hint_until = None;
            action.interacting = true;
            ui.ctx().request_repaint();
        }
        if let Some(until) = state.hint_until {
            let now = std::time::Instant::now();
            if now < until && state.sheet.is_none() {
                let text = if is_trackpad {
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).zoom_hint_trackpad
                } else {
                    crate::i18n::viewer::viewer_t(crate::i18n::lang()).zoom_hint_direct
                };
                let mut job = egui::text::LayoutJob::simple_singleline(
                    text.to_owned(),
                    FontId::proportional(TINY),
                    pal().text,
                );
                job.wrap =
                    egui::text::TextWrapping::truncate_at_width((area.width() - 32.0).max(40.0));
                let galley = ui.painter().layout_job(job);
                let gpos = pos2(
                    area.center().x - galley.size().x * 0.5,
                    pill.top() - galley.size().y - 10.0,
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(gpos - vec2(8.0, 4.0), galley.size() + vec2(16.0, 8.0)),
                    8,
                    pal().wash,
                );
                ui.painter().galley(gpos, galley, pal().text);
                ui.ctx()
                    .request_repaint_after(until.saturating_duration_since(now));
            } else if now >= until {
                state.hint_until = None;
            }
        }
    }
}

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
        pal().wash,
        Stroke::new(0.8, pal().line),
        StrokeKind::Inside,
    );
}

fn tool(ui: &egui::Ui, rect: Rect, icon: Icon, label: &str, selected: bool, marked: bool) -> bool {
    let response = ui.interact(rect, ui.id().with(("tool", label)), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
    });
    let response = crate::ui::controls::annotate(
        response,
        label,
        crate::a11y_core::A11yRole::Button,
        None,
        selected,
    );
    let p = ui.painter();
    if selected || response.hovered() || response.is_pointer_button_down_on() {
        p.rect_filled(
            rect.shrink(3.0),
            9,
            if selected {
                pal().selection
            } else {
                pal().hover
            },
        );
    }
    let color = if selected || icon == Icon::Expand {
        pal().accent_light
    } else {
        pal().text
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
        p.circle_filled(center + vec2(12.0, -7.0), 2.6, pal().green);
    }
    if caption {
        p.text(
            rect.center() + vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(TINY),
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
        pal().wash,
        Stroke::NONE,
        StrokeKind::Inside,
    );
    if let Some(rect) = back {
        let response = ui.interact(rect, ui.id().with("viewer-back"), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                crate::i18n::viewer::viewer_t(crate::i18n::lang()).back,
            )
        });
        let tint = if response.hovered() {
            pal().accent_light
        } else {
            pal().text
        };
        paint_icon(
            p,
            Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
            Icon::ArrowLeft,
            tint,
        );
        if response.clicked() {
            action.back = true;
        }
    }
    let left = back.map_or(bar.left() + 12.0, |rect| rect.right() + layout::GAP);
    let mut right = bar.right() - 12.0;
    // The control word goes on the right, in the colour of what it means.
    let capsule = capsule_overlay(ui.ctx());
    let lang_en = crate::native_fields::lang_en(ui.ctx());
    let word = view.control.word_for(capsule.as_ref(), lang_en);
    let color = match capsule.as_ref().map(|c| c.kind) {
        Some(CapsuleKind::Controlling) => pal().green,
        Some(CapsuleKind::Requesting) | Some(CapsuleKind::Unavailable) => pal().amber,
        Some(CapsuleKind::ViewOnly) => pal().accent_light,
        None if view.control.holding() => pal().green,
        None if view.control.state == ControlState::Asking => pal().amber,
        None => pal().accent_light,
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
            pal().muted,
        );
        right = note.left() - layout::GAP;
    }
    let title = if view.alias.is_empty() {
        crate::i18n::viewer::viewer_t(crate::i18n::lang()).remote_picture
    } else {
        &view.alias
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        FontId::proportional(SMALL),
        pal().text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(1.0));
    let galley = p.layout_job(job);
    p.galley(
        pos2(left, bar.center().y - galley.size().y * 0.5),
        galley,
        pal().text,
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
        .map(|(i, text)| (text, if i == 0 { pal().green } else { pal().text }))
        .collect::<Vec<_>>();
    if let Some(reason) = view.control.blocked() {
        lines.push((reason, pal().amber));
    }
    if !view.error.is_empty() {
        lines.push((view.error, pal().red));
    }
    if lines.is_empty() {
        return None;
    }
    let p = ui.painter();
    let width = (hud.safe.width() - layout::RAIL - 20.0).clamp(1.0, 226.0);
    let galleys: Vec<_> = lines
        .into_iter()
        .map(|(text, color)| {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                FontId::monospace(TINY),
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
    let top = hud.bar.map_or(hud.safe.top(), |bar| bar.bottom()) + padding.y;
    let rect = Rect::from_min_size(pos2(hud.safe.left(), top), size + padding * 2.0);
    let rect = rect.intersect(hud.safe);
    if rect.width() < size.x || rect.height() < size.y {
        return None;
    }
    if hud.sheet.is_some_and(|pane| pane.intersects(rect)) {
        return None;
    }
    if !paint {
        return Some(rect);
    }
    p.rect_filled(
        rect,
        CornerRadius {
            se: 9,
            ..Default::default()
        },
        pal().wash,
    );
    let mut pos = rect.min + padding;
    for line in galleys {
        let height = line.size().y;
        p.galley(pos, line, pal().text);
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
        panels::Readout::Control => view.control.word_for(
            capsule_overlay(ui.ctx()).as_ref(),
            crate::native_fields::lang_en(ui.ctx()),
        ),
        panels::Readout::Stream => {
            if view.limit.is_empty() {
                view.summary.to_owned()
            } else {
                format!("{} · {}", view.summary, view.limit)
            }
        }
    };
    let color = match section.readout {
        panels::Readout::Control if view.control.holding() => pal().green,
        panels::Readout::Control if view.control.state == ControlState::Asking => pal().amber,
        panels::Readout::Control => pal().accent_light,
        panels::Readout::Zoom => pal().accent_light,
        _ => pal().muted,
    };
    caption(ui, section.title, &note, color);
    for row in section.rows {
        let slots = row.entries;
        for (slot, rect) in slots.iter().zip(row_rects(ui, slots.len())) {
            let picked = picked(*slot, view);
            let is_toggle = matches!(
                slot,
                Slot::SmartGestures | Slot::TwoFingerRight | Slot::NaturalScroll | Slot::Haptics
            );
            let color = if *slot == Slot::Close {
                pal().red
            } else {
                pal().text
            };
            if !chip(ui, rect, slot.label(), picked, color) || (picked && !is_toggle) {
                continue;
            }
            match *slot {
                Slot::Mode(_) => action.toggle_mode = true,
                Slot::Zoom(preset) => action.zoom_preset = Some(preset),
                Slot::SmartGestures => action.toggle_smart_gestures = true,
                Slot::TwoFingerRight => action.toggle_two_finger_right = true,
                Slot::NaturalScroll => action.toggle_natural_scroll = true,
                Slot::SensLow => action.trackpad_sensitivity = Some(0.8),
                Slot::SensStd => action.trackpad_sensitivity = Some(1.0),
                Slot::SensHigh => action.trackpad_sensitivity = Some(1.5),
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
        Slot::NaturalScroll => view.trackpad_natural_scroll,
        Slot::SensLow => (view.trackpad_sensitivity - 0.8).abs() < 0.05,
        Slot::SensStd => (view.trackpad_sensitivity - 1.0).abs() < 0.05,
        Slot::SensHigh => (view.trackpad_sensitivity - 1.5).abs() < 0.05,
        Slot::Haptics => view.haptics,
        _ => false,
    }
}

/// Session-local screen orientation row (≥48dp chips, ≥8dp gaps), top of sheet.
fn orientation_section(ui: &mut egui::Ui, action: &mut ViewerAction) {
    let strings = capsule_strings(crate::native_fields::lang_en(ui.ctx()));
    caption(ui, strings.orientation_title, "", pal().muted);
    let choice = orientation_choice_for_ui(ui.ctx());
    let labels = [
        strings.orient_follow,
        strings.orient_landscape,
        strings.orient_portrait,
    ];
    let choices = [
        ViewerOrientationChoice::FollowSystem,
        ViewerOrientationChoice::Landscape,
        ViewerOrientationChoice::Portrait,
    ];
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let stride = (rect.width() + 8.0) / 3.0;
    let cell_w = (stride - 8.0).max(1.0);
    for (i, (label, c)) in labels.iter().zip(choices.iter()).enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(i as f32 * stride, 0.0), vec2(cell_w, 48.0));
        let picked = choice == *c;
        if chip(
            ui,
            r,
            label,
            picked,
            if picked {
                pal().accent_light
            } else {
                pal().text
            },
        ) {
            action.orientation_choice = Some(*c);
            action.interacting = true;
        }
    }
}

fn operations_sheet(ui: &mut egui::Ui, rect: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    let sections = panels::operations(view.control.holding());
    let reserve = layout::ROW + layout::GAP;
    let body_bottom = (rect.bottom() - reserve).max(rect.top());
    let body_rect = Rect::from_min_max(rect.min, pos2(rect.max.x, body_bottom));
    sheet(ui, body_rect, "operations", |ui| {
        orientation_section(ui, action);
        for piece in sections {
            section(ui, piece, view, action);
        }
    });
    // Fixed explicit leave-session button outside the scrolling rows. The
    // sheet's outer pane and sheet_height stay unchanged, so rows never move
    // under it and tapping it always means leaving the session (via request_leave_session).
    let bottom = (body_bottom + layout::ROW).min(rect.bottom() - layout::GAP);
    let button_rect = Rect::from_min_max(
        pos2(rect.left() + layout::PAD, body_bottom),
        pos2(rect.right() - layout::PAD, bottom),
    );
    if button_rect.is_positive() {
        let response = ui.interact(
            button_rect,
            ui.id().with("viewer-leave-session"),
            Sense::click(),
        );
        let label = crate::i18n::viewer::viewer_t(crate::i18n::lang()).leave_session;
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        let fill = if response.is_pointer_button_down_on() || response.hovered() {
            Color32::from_rgb(84, 36, 44)
        } else {
            Color32::from_rgb(62, 28, 35)
        };
        ui.painter().rect_filled(button_rect, 10, fill);
        ui.painter().text(
            button_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(SMALL),
            pal().text,
        );
        if response.clicked() {
            action.leave_session = true;
        }
    }
}

/// The shortcut keys: the four modifiers that latch, and the keys a phone has
/// no other way to send.
fn shortcuts(ui: &mut egui::Ui, rect: Rect, view: &Picture<'_>, action: &mut ViewerAction) {
    sheet(ui, rect, "shortcuts", |ui| shortcut_rows(ui, view, action));
}

fn shortcut_rows(ui: &mut egui::Ui, view: &Picture<'_>, action: &mut ViewerAction) {
    caption(
        ui,
        crate::i18n::viewer::viewer_t(crate::i18n::lang()).shortcuts,
        crate::i18n::viewer::viewer_t(crate::i18n::lang()).shortcut_modifiers_hint,
        pal().muted,
    );
    let mut keys = keys::MODIFIERS
        .iter()
        .chain(keys::bar_chips())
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
                if modifier {
                    pal().accent_light
                } else {
                    pal().text
                },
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
        Stroke::new(0.8, pal().line),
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
        pal().text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (note.left() - rect.left() - layout::GAP).max(1.0),
    );
    let galley = p.layout_job(job);
    p.galley(
        rect.left_center() - vec2(0.0, galley.size().y * 0.5),
        galley,
        pal().text,
    );
}

fn chip(ui: &egui::Ui, rect: Rect, text: &str, picked: bool, color: Color32) -> bool {
    let response = ui.interact(
        rect,
        ui.id()
            .with(("chip", text, rect.min.x.to_bits(), rect.min.y.to_bits())),
        Sense::click(),
    );
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, picked, text));
    let fill = if picked || response.is_pointer_button_down_on() {
        pal().selection
    } else if response.hovered() {
        pal().hover
    } else {
        pal().surface
    };
    ui.painter().rect_filled(rect, 8, fill);
    if picked {
        ui.painter().rect_stroke(
            rect,
            8,
            Stroke::new(1.5, pal().border_focus),
            StrokeKind::Inside,
        );
        let cy = rect.center().y;
        let ck = Stroke::new(2.0, pal().checkmark_color());
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 5.0, cy),
                egui::pos2(rect.left() + 8.5, cy + 3.5),
            ],
            ck,
        );
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 8.5, cy + 3.5),
                egui::pos2(rect.left() + 14.0, cy - 4.0),
            ],
            ck,
        );
    }
    let text_left = rect.left() + if picked { 18.0 } else { 6.0 };
    let text_w = (rect.right() - 6.0 - text_left).max(4.0);
    let text_color = if picked { pal().accent_light } else { color };
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        FontId::proportional(SMALL),
        text_color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
    let galley = ui.painter().layout_job(job);
    let gx = text_left + ((text_w - galley.size().x) * 0.5).max(0.0);
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(gx, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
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
        let mut owners = std::collections::BTreeMap::new();
        super::drive(
            events,
            gesture,
            mouse,
            hud.area,
            target,
            true,
            hud,
            None,
            &[],
            &mut owners,
            false,
        )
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
            zoom: 1.0,
            smart_gestures: true,
            two_finger_right: true,
            haptics: false,
            trackpad_sensitivity: 1.0,
            trackpad_natural_scroll: false,
            trackpad_accel: 1,
            latched: &[],
        }
    }

    /// Faithful replica of egui-winit 0.36 `State::on_touch` with
    /// `simulate_touch_screen = false`: only `pointer_touch_id` produces the
    /// mirror pointer events, `Ended` emits `PointerButton(false)` then
    /// `PointerGone`, and `Cancelled` emits only `PointerGone`.
    #[derive(Default, Debug)]
    struct TouchMirror {
        pointer_touch_id: Option<u64>,
        pointer_pos: Option<Pos2>,
    }

    impl TouchMirror {
        fn touch(&mut self, id: u64, phase: TouchPhase, pos: Pos2) -> Vec<Event> {
            let mut out = vec![Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(id),
                phase,
                pos,
                force: None,
            }];
            if self.pointer_touch_id.is_none() || self.pointer_touch_id == Some(id) {
                match phase {
                    TouchPhase::Start => {
                        self.pointer_touch_id = Some(id);
                        self.pointer_pos = Some(pos);
                        out.push(Event::PointerMoved(pos));
                        out.push(button(pos, PointerButton::Primary, true));
                    }
                    TouchPhase::Move => {
                        self.pointer_pos = Some(pos);
                        out.push(Event::PointerMoved(pos));
                    }
                    TouchPhase::End => {
                        self.pointer_touch_id = None;
                        if let Some(at) = self.pointer_pos {
                            out.push(button(at, PointerButton::Primary, false));
                        }
                        self.pointer_pos = None;
                        out.push(Event::PointerGone);
                    }
                    TouchPhase::Cancel => {
                        self.pointer_touch_id = None;
                        self.pointer_pos = None;
                        out.push(Event::PointerGone);
                    }
                }
            }
            out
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
        trackpad: Trackpad,
        raw_ns: i64,
        control: Control,
        sent: Vec<Action>,
        toggles: usize,
        focused: bool,
        pass_gesture: bool,
        chrome: bool,
        mirror: TouchMirror,
        wire_held: u32,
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
                trackpad: Trackpad::default(),
                raw_ns: 1_000_000_000,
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
                focused: true,
                pass_gesture: true,
                chrome: true,
                mirror: TouchMirror::default(),
                wire_held: 0,
            };
            frame.tick(vec![]);
            frame
        }

        fn tick(&mut self, events: Vec<Event>) -> ViewerAction {
            self.tick_action(events, ViewerAction::default())
        }

        fn tick_action(&mut self, events: Vec<Event>, mut action: ViewerAction) -> ViewerAction {
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                focused: self.focused,
                ..Default::default()
            };
            let mut tapped = false;
            let control = self.control.clone();
            let mut gesture = if self.pass_gesture {
                Some(&mut self.gesture)
            } else {
                None
            };
            let mut raw: Vec<trackpad::RawTouch> = Vec::new();
            for ev in &input.events {
                if let Event::Touch { id, phase, pos, .. } = ev {
                    let kind = match phase {
                        TouchPhase::Start => trackpad::RawKind::Down,
                        TouchPhase::Move => trackpad::RawKind::Move,
                        TouchPhase::End => trackpad::RawKind::Up,
                        TouchPhase::Cancel => trackpad::RawKind::Cancel,
                    };
                    self.raw_ns += 16_000_000;
                    raw.push(trackpad::RawTouch {
                        id: id.0,
                        kind,
                        px: *pos,
                        time_ns: self.raw_ns,
                    });
                }
            }
            if !self.pass_gesture {
                let _ = self.trackpad.release();
            }
            let mut trackpad_arg = if self.pass_gesture {
                Some(&mut self.trackpad)
            } else {
                None
            };
            let state = &mut self.state;
            let sent = &mut self.sent;
            let wire_held = &mut self.wire_held;
            let chrome = self.chrome;
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut view = viewer(control.clone());
                view.texture = Some(&self.texture);
                view.chrome = chrome;
                picture(
                    ui,
                    state,
                    view,
                    &mut action,
                    &mut tapped,
                    gesture.as_deref_mut(),
                    trackpad_arg.as_deref_mut(),
                    &raw,
                    &mut |events: &[Action]| {
                        for event in events {
                            if let Action::Button { button, down } = *event {
                                if down {
                                    *wire_held |= button;
                                } else {
                                    *wire_held &= !button;
                                }
                            }
                        }
                        sent.extend_from_slice(events);
                    },
                );
            });
            output.textures_delta.clear();
            self.toggles += usize::from(tapped);
            action
        }

        fn touch(&mut self, id: u64, phase: TouchPhase, pos: Pos2) -> ViewerAction {
            let events = self.mirror.touch(id, phase, pos);
            self.tick(events)
        }

        fn tap(&mut self, pos: Pos2) -> ViewerAction {
            self.tap_touch(1, pos)
        }

        fn tap_touch(&mut self, id: u64, pos: Pos2) -> ViewerAction {
            self.touch(id, TouchPhase::Start, pos);
            let action = self.touch(id, TouchPhase::End, pos);
            self.tick(vec![]);
            action
        }

        fn pointer_click(&mut self, pos: Pos2) {
            self.tick(vec![
                Event::PointerMoved(pos),
                button(pos, PointerButton::Primary, true),
            ]);
            self.tick(vec![button(pos, PointerButton::Primary, false)]);
            self.tick(vec![]);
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
            assert!(state.has_open_sheet());
            state.close_sheet();
            hud.show();
            assert!(!state.has_open_sheet() && hud.visible());
            // Closing a sheet itself leaves button bookkeeping to unified release.
            assert_eq!(state.mouse.held, gesture::LEFT);
            assert_eq!(state.mouse.local, gesture::RIGHT);
            let mut out = Vec::new();
            state.release_mouse(&mut out);
            assert_eq!(
                out,
                [Action::Button {
                    button: gesture::LEFT,
                    down: false
                }]
            );
            assert_eq!(state.mouse.held, 0);
            assert_eq!(state.mouse.local, 0);
            assert!(state.mouse.at.is_none());
            hud.hide();
            assert!(!hud.visible());
            hud.show();
            assert!(hud.visible());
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
                        orientation_section(ui, &mut action);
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
            self.tick(vec![
                touch_ev(11, TouchPhase::Start, a),
                touch_ev(22, TouchPhase::Start, b),
            ]);
            self.tick(vec![
                touch_ev(11, TouchPhase::End, a),
                touch_ev(22, TouchPhase::End, b),
            ]);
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
        h.tick(vec![
            touch_ev(1, TouchPhase::Start, p1),
            touch_ev(2, TouchPhase::Start, p2),
        ]);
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
        h.tick(vec![
            touch_ev(1, TouchPhase::End, p1),
            touch_ev(2, TouchPhase::End, p2),
        ]);
        assert!(
            h.state.viewport.is_zoomed(),
            "pinch zoomed: {}",
            h.state.viewport.zoom
        );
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
        h.tick(vec![
            touch_ev(1, TouchPhase::Start, a0),
            touch_ev(2, TouchPhase::Start, b0),
        ]);
        for step in 1..=10 {
            let dy = step as f32 * -6.0;
            h.tick(vec![
                touch_ev(1, TouchPhase::Move, pos2(a0.x, a0.y + dy)),
                touch_ev(2, TouchPhase::Move, pos2(b0.x, b0.y + dy)),
            ]);
        }
        h.tick(vec![
            touch_ev(1, TouchPhase::End, pos2(a0.x, y0 - 60.0)),
            touch_ev(2, TouchPhase::End, pos2(b0.x, y0 - 60.0)),
        ]);
        assert!(!h.state.viewport.is_zoomed());
        assert!(
            h.sent
                .iter()
                .any(|a| matches!(a, Action::Wheel { dy, .. } if *dy < 0)),
            "{}",
            h.sent.len()
        );
        assert!(!h.sent.iter().any(|a| matches!(a, Action::Button { .. })));
        assert_eq!(h.toggles, 0);
    }

    #[test]
    fn two_finger_tap_right_clicks_immediately_and_preset_zoom_and_reset_still_work() {
        let screen = area(411.0, 891.0);
        let mut h = Harness::new(screen, true);
        let c = clean_point(screen, &h.state, &h.control);
        h.tap_two(c - vec2(20.0, 0.0), c + vec2(20.0, 0.0));
        h.tap_two(c - vec2(20.0, 0.0), c + vec2(20.0, 0.0));
        assert!(!h.state.viewport.is_zoomed());
        let right_downs = h
            .sent
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    Action::Button {
                        button: gesture::RIGHT,
                        down: true
                    }
                )
            })
            .count();
        assert_eq!(
            right_downs, 2,
            "two two-finger taps each right click immediately, no 280ms/SmartZoom: {:?}",
            h.sent
        );

        let mut act = ViewerAction::default();
        act.zoom_preset = Some(ZoomPreset::Detail);
        h.tick_action(vec![], act);
        assert!(h.state.viewport.is_zoomed());
        assert!((h.state.viewport.zoom - 2.5).abs() < 1e-3);
        h.state.reset_zoom();
        assert!(!h.state.viewport.is_zoomed());
    }

    #[test]
    fn watching_mode_supports_local_pinch_zoom_and_clean_tap_still_toggles() {
        let screen = area(411.0, 891.0);
        let mut w = Harness::new(screen, false);
        let fit = layout::picture_rect(screen, vec2(1920.0, 1080.0));
        let a0 = pos2(160.0, fit.center().y);
        let b0 = pos2(220.0, fit.center().y);
        w.tick(vec![
            touch_ev(1, TouchPhase::Start, a0),
            touch_ev(2, TouchPhase::Start, b0),
        ]);
        for step in 1..=8 {
            let k = step as f32 * 10.0;
            w.tick(vec![
                touch_ev(1, TouchPhase::Move, pos2(a0.x - k, a0.y)),
                touch_ev(2, TouchPhase::Move, pos2(b0.x + k, b0.y)),
            ]);
        }
        w.tick(vec![
            touch_ev(1, TouchPhase::End, pos2(a0.x - 80.0, a0.y)),
            touch_ev(2, TouchPhase::End, pos2(b0.x + 80.0, b0.y)),
        ]);
        assert!(w.state.viewport.is_zoomed());
        assert!(w.sent.is_empty());
        assert_eq!(w.toggles, 0);
        w.tap(screen.center());
        assert_eq!(w.toggles, 1);
    }
    #[test]
    fn trackpad_two_finger_double_tap_right_clicks_without_zoom_and_button_zooms_2_5x() {
        let screen = area(891.0, 411.0);
        let mut h = Harness::new(screen, true);
        h.gesture.set_mode(gesture::Mode::Trackpad);
        h.control.mode = gesture::Mode::Trackpad;
        h.trackpad.set_cursor(pos2(0.5, 0.5));
        let spot = pos2(screen.left() + 200.0, screen.center().y);
        h.tap_two(pos2(spot.x - 20.0, spot.y), pos2(spot.x + 20.0, spot.y));
        h.tap_two(pos2(spot.x - 20.0, spot.y), pos2(spot.x + 20.0, spot.y));
        assert!(
            !h.state.viewport.is_zoomed(),
            "trackpad two-finger double tap never 2.5x zooms"
        );
        let right_downs = h
            .sent
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    Action::Button {
                        button: gesture::RIGHT,
                        down: true
                    }
                )
            })
            .count();
        let right_ups = h
            .sent
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    Action::Button {
                        button: gesture::RIGHT,
                        down: false
                    }
                )
            })
            .count();
        assert_eq!(
            (right_downs, right_ups),
            (2, 2),
            "two immediate right clicks: {:?}",
            h.sent
        );
        assert!(!h.sent.iter().any(|a| matches!(
            a,
            Action::Button {
                button: gesture::LEFT,
                ..
            }
        )));

        // Panel 2.5x preset still works in trackpad mode.
        let mut act = ViewerAction::default();
        act.zoom_preset = Some(ZoomPreset::Detail);
        h.tick_action(vec![], act);
        assert!(h.state.viewport.is_zoomed());
        assert!(
            (h.state.viewport.zoom - 2.5).abs() < 1e-3,
            "zoom={}",
            h.state.viewport.zoom
        );
    }

    const LEFT_DOWN: Action = Action::Button {
        button: gesture::LEFT,
        down: true,
    };
    const LEFT_UP: Action = Action::Button {
        button: gesture::LEFT,
        down: false,
    };

    fn clean_point(screen: Rect, state: &ViewerState, control: &Control) -> Pos2 {
        let tools = if control.holding() { 4 } else { 2 };
        let layout = Layout::new(layout::Input {
            area: screen,
            size: vec2(1920.0, 1080.0),
            chrome: true,
            tools,
            sheet: None,
            sheet_height: 0.0,
        });
        let full = state.viewport.full_rect(screen, vec2(1920.0, 1080.0));
        for fx in [0.3_f32, 0.5, 0.7] {
            for fy in [0.4_f32, 0.5, 0.6] {
                let p = pos2(
                    full.left() + full.width() * fx,
                    full.top() + full.height() * fy,
                );
                if full.contains(p) && !layout.contains(p) && !zoom_pill_rect(screen).contains(p) {
                    return p;
                }
            }
        }
        panic!("no clean tap point on {screen:?}");
    }

    fn assert_h_clean(h: &Harness, label: &str) {
        assert_eq!(
            h.wire_held, 0,
            "{label}: simulated remote mask not zero: {:?}",
            h.sent
        );
        assert!(
            h.gesture.local_contacts_empty(),
            "{label}: gesture contacts remain"
        );
        assert!(
            h.trackpad.local_contacts_empty(),
            "{label}: trackpad contacts remain"
        );
        assert!(
            h.state.touch_owners.is_empty(),
            "{label}: touch_owners remain"
        );
        assert_eq!(h.state.mouse.held, 0, "{label}: mouse.held nonzero");
        assert_eq!(h.state.mouse.local, 0, "{label}: mouse.local nonzero");
    }

    fn assert_clean_tap(h: &mut Harness) {
        h.control.state = ControlState::Holding;
        h.control.granted = true;
        h.control.held_by = None;
        h.focused = true;
        h.pass_gesture = true;
        h.state.sheet = None;
        h.state.viewport.reset();
        let _ = h.gesture.set_holding(true);
        let pos = clean_point(h.screen, &h.state, &h.control);
        h.sent.clear();
        h.tap_touch(9001, pos);
        let downs: Vec<_> = h
            .sent
            .iter()
            .filter(|a| matches!(a, Action::Button { down: true, .. }))
            .collect();
        let ups: Vec<_> = h
            .sent
            .iter()
            .filter(|a| matches!(a, Action::Button { down: false, .. }))
            .collect();
        assert_eq!(
            downs.as_slice(),
            [&LEFT_DOWN],
            "clean tap down pair: {:?}",
            h.sent
        );
        assert_eq!(
            ups.as_slice(),
            [&LEFT_UP],
            "clean tap up pair: {:?}",
            h.sent
        );
        assert_h_clean(h, "after clean tap");
    }

    #[test]
    fn trackpad_first_tap_in_picture_sends_only_paired_click_end_to_end() {
        for cursor in [pos2(0.5, 0.5), pos2(0.23, 0.61)] {
            let mut h = Harness::new(area(800.0, 360.0), true);
            h.gesture.set_mode(gesture::Mode::Trackpad);
            h.control.mode = gesture::Mode::Trackpad;
            h.trackpad.set_cursor(cursor);
            h.gesture.set_cursor(cursor);
            let pos = clean_point(h.screen, &h.state, &h.control);
            h.sent.clear();
            h.tap_touch(1, pos);
            assert_eq!(
                h.sent,
                vec![LEFT_DOWN, LEFT_UP],
                "first tap cursor {cursor:?} sends only one pair"
            );
            assert_eq!(h.trackpad.cursor(), cursor, "tap did not move cursor");
            assert_eq!(h.toggles, 0, "tap did not toggle HUD");
            assert_h_clean(&h, "trackpad first tap");

            // After a swipe moved the cursor, a subsequent tap still sends no extra Move.
            h.touch(2, TouchPhase::Start, pos);
            h.touch(2, TouchPhase::Move, pos + vec2(80.0, 30.0));
            h.touch(2, TouchPhase::End, pos + vec2(80.0, 30.0));
            h.sent.clear();
            h.tap_touch(3, pos);
            assert_eq!(
                h.sent,
                vec![LEFT_DOWN, LEFT_UP],
                "tap after swipe sends only one pair"
            );
            assert_h_clean(&h, "trackpad tap after swipe");
        }
    }

    #[test]
    fn direct_drag_releases_on_sheet_open_close_and_interrupts() {
        let screen = area(891.0, 411.0);
        // 1) Real touch left drag -> real tool click opens Operations sheet.
        {
            let mut h = Harness::new(screen, true);
            let p = clean_point(screen, &h.state, &h.control);
            h.touch(50, TouchPhase::Start, p);
            h.touch(50, TouchPhase::Move, p + vec2(60.0, 10.0));
            assert_ne!(
                h.wire_held & gesture::LEFT,
                0,
                "precondition: left drag down on wire"
            );

            let layout = Layout::new(layout::Input {
                area: screen,
                size: vec2(1920., 1080.),
                chrome: true,
                tools: 4,
                sheet: None,
                sheet_height: 0.0,
            });
            h.pointer_click(layout.tool(0, 4).center());
            assert_eq!(h.state.sheet, Some(Sheet::Operations));
            assert_h_clean(&h, "after opening Operations mid-drag");

            // Lifting or moving the original finger afterwards emits no stuck button.
            h.touch(50, TouchPhase::Move, p + vec2(120.0, 10.0));
            h.touch(50, TouchPhase::End, p + vec2(120.0, 10.0));
            assert_h_clean(&h, "after late finger lift");

            // Tap outside the sheet dismisses it without clicking or toggling.
            h.pointer_click(pos2(155.0, screen.center().y));
            assert_eq!(h.state.sheet, None);
            assert_h_clean(&h, "after outside close");
            assert_clean_tap(&mut h);
        }

        // 2) Open sheet -> bar back emits unified action.back (never action.close);
        //    host's perform_back(CloseViewerSheet) then closes sheet + releases input.
        {
            let portrait = area(411.0, 891.0);
            let mut h = Harness::new(portrait, true);
            h.state.sheet = Some(Sheet::Operations);
            h.tick(vec![]);
            h.state.mouse.held = gesture::LEFT | 16;
            h.wire_held = gesture::LEFT | 16;
            h.pass_gesture = false;
            let hud = Layout::new(layout::Input {
                area: portrait,
                size: vec2(1920., 1080.),
                chrome: true,
                tools: 4,
                sheet: Some(Sheet::Operations),
                sheet_height: sheet_height(Sheet::Operations, &viewer(h.control.clone())),
            });
            let back = hud.back.expect("bar back rect");
            h.tick(vec![
                Event::PointerMoved(back.center()),
                button(back.center(), PointerButton::Primary, true),
            ]);
            let action = h.tick(vec![button(back.center(), PointerButton::Primary, false)]);
            assert!(action.back, "bar back must request unified Back");
            assert!(
                !action.close,
                "bar back must never close the session directly"
            );
            assert_eq!(
                h.state.sheet,
                Some(Sheet::Operations),
                "picture leaves sheet stacking decision to shared Back executor"
            );
            // Mirrors execute_back(CloseViewerSheet) + release_remote_inputs.
            h.state.close_sheet();
            let mut rel = h.gesture.release();
            h.state.release_mouse(&mut rel);
            for a in &rel {
                if let Action::Button { button, down } = *a {
                    if down {
                        h.wire_held |= button;
                    } else {
                        h.wire_held &= !button;
                    }
                }
            }
            assert_eq!(h.state.sheet, None);
            assert_h_clean(&h, "bar back close sheet via perform_back");
            assert_clean_tap(&mut h);
        }

        // 3) Shortcut sheet forced closed by chrome loss / non-holding while mouse held and gesture=None.
        for force in [0_u8, 1, 2] {
            let mut h = Harness::new(screen, true);
            h.state.sheet = Some(Sheet::Shortcuts);
            h.tick(vec![]);
            h.state.mouse.held = gesture::LEFT | 32;
            h.wire_held = gesture::LEFT | 32;
            h.pass_gesture = false;
            match force {
                0 => {
                    h.chrome = false; // !view.chrome forces sheet = None
                    h.tick(vec![]);
                }
                1 => {
                    h.control.state = ControlState::Viewing; // non-Holding forces Shortcuts closed
                    h.tick(vec![]);
                }
                _ => {
                    let mut action = ViewerAction::default();
                    action.keyboard = true; // interrupt release with gesture=None
                    h.tick_action(vec![], action);
                }
            }
            assert_eq!(h.state.sheet, None, "force={force}");
            assert_h_clean(&h, "forced close / interrupt with gesture=None");
            assert_clean_tap(&mut h);
        }
    }

    #[test]
    fn zoom_preset_and_pill_release_held_buttons_and_clean_tap_follows() {
        let screen = area(800.0, 360.0);
        for preset in [ZoomPreset::Fit, ZoomPreset::Detail] {
            let mut h = Harness::new(screen, true);
            let p = clean_point(screen, &h.state, &h.control);
            h.touch(70, TouchPhase::Start, p);
            h.touch(70, TouchPhase::Move, p + vec2(70.0, 0.0));
            assert_ne!(h.wire_held & gesture::LEFT, 0);
            let mut action = ViewerAction::default();
            action.zoom_preset = Some(preset);
            h.tick_action(vec![], action);
            assert_h_clean(&h, "zoom_preset mid left drag");
            assert_clean_tap(&mut h);
        }

        // Physical Middle+Extra1 held (Primary left free for pill tap), tap reset pill.
        {
            let mut h = Harness::new(screen, true);
            let mut action = ViewerAction::default();
            action.zoom_preset = Some(ZoomPreset::Detail);
            h.tick_action(vec![], action);
            assert!(h.state.viewport.is_zoomed());
            let p = clean_point(screen, &h.state, &h.control);
            h.tick(vec![
                Event::PointerMoved(p),
                button(p, PointerButton::Middle, true),
                button(p, PointerButton::Extra1, true),
            ]);
            assert_eq!(h.wire_held, 16 | 32, "physical Middle+Extra1 held");
            // egui potential_click_id is shared across buttons: a Middle press on picture
            // set it to background; release Primary once elsewhere (Middle stays held)
            // so pill click's potential_click_id starts clean.
            h.tap(p + vec2(12.0, 0.0));
            assert!(
                h.state.mouse.held & 16 != 0,
                "Middle still held before pill tap"
            );
            h.sent.clear();
            h.tap(zoom_pill_rect(screen).center());
            assert!(!h.state.viewport.is_zoomed(), "pill restored fit");
            assert!(
                h.sent.contains(&Action::Button {
                    button: 16,
                    down: false
                }),
                "pill sent Middle UP: {:?}",
                h.sent
            );
            assert!(
                h.sent.contains(&Action::Button {
                    button: 32,
                    down: false
                }),
                "pill sent Extra1 UP: {:?}",
                h.sent
            );
            assert_h_clean(&h, "after zoom pill click");
            assert_clean_tap(&mut h);
        }
    }

    #[test]
    fn holding_granted_holder_focus_and_pointer_gone_all_release() {
        let screen = area(800.0, 360.0);
        for touch_source in [true, false] {
            // Each closure builds a Harness already holding left drag (touch or physical Left+Middle).
            let build = |touch_source: bool| {
                let mut h = Harness::new(screen, true);
                let p = clean_point(screen, &h.state, &h.control);
                if touch_source {
                    h.touch(60, TouchPhase::Start, p);
                    h.touch(60, TouchPhase::Move, p + vec2(60.0, 8.0));
                    assert_ne!(h.wire_held & gesture::LEFT, 0);
                } else {
                    h.tick(vec![
                        Event::PointerMoved(p),
                        button(p, PointerButton::Primary, true),
                        button(p, PointerButton::Middle, true),
                    ]);
                    assert_eq!(h.wire_held, gesture::LEFT | 16);
                }
                h
            };

            for kind in 0..=8 {
                let mut h = build(touch_source);
                match kind {
                    0 => {
                        h.control.state = ControlState::Viewing;
                        h.tick(vec![]);
                    }
                    1 => {
                        h.control.granted = false;
                        h.tick(vec![]);
                    }
                    2 => {
                        h.control.held_by = Some("peer".to_owned());
                        h.tick(vec![]);
                    }
                    3 => {
                        h.focused = false;
                        h.tick(vec![Event::WindowFocused(false)]);
                    }
                    4 => {
                        // focused flag still true: exercises drive()'s WindowFocused(false) branch.
                        h.tick(vec![Event::WindowFocused(false)]);
                    }
                    5 if touch_source => {
                        // Cancel sequence (Touch Cancel + mirror PointerGone, no PointerButton UP).
                        let evs = h.mirror.touch(
                            60,
                            TouchPhase::Cancel,
                            clean_point(screen, &h.state, &h.control),
                        );
                        h.tick(evs);
                    }
                    5 => {
                        h.tick(vec![Event::PointerGone]);
                    }
                    6 => {
                        // holding ALREADY false when the release runs: UP must still be sent.
                        h.control.state = ControlState::Viewing;
                        h.pass_gesture = touch_source; // gesture=None for mouse-held case; keep touch gesture attached
                        let mut action = ViewerAction::default();
                        action.settings = true; // interrupt path with holding=false
                        h.tick_action(vec![], action);
                    }
                    7 => {
                        // App-level unified release equivalent after picture.
                        let mut local = h.gesture.release();
                        h.state.release_mouse(&mut local);
                        local.extend(h.trackpad.release());
                        for a in local {
                            if let Action::Button {
                                button,
                                down: false,
                            } = a
                            {
                                h.wire_held &= !button;
                            }
                        }
                        h.tick(vec![]);
                    }
                    _ => {
                        // Mode switch pattern: unified release then set_mode.
                        let mut local = h.gesture.release();
                        h.state.release_mouse(&mut local);
                        let extra = h.gesture.set_mode(h.gesture.mode().other());
                        local.extend(extra);
                        local.extend(h.trackpad.release());
                        for a in local {
                            if let Action::Button {
                                button,
                                down: false,
                            } = a
                            {
                                h.wire_held &= !button;
                            }
                        }
                        h.tick(vec![]);
                    }
                }
                assert_h_clean(&h, &format!("touch_source={touch_source} kind={kind}"));
                assert_clean_tap(&mut h);
            }
        }

        // Combined: touch drag + physical Left+Middle both held, Touch Cancel and PointerGone release all.
        {
            let mut h = Harness::new(screen, true);
            let p = clean_point(screen, &h.state, &h.control);
            h.tick(vec![
                Event::PointerMoved(p + vec2(5.0, 0.0)),
                button(p + vec2(5.0, 0.0), PointerButton::Primary, true),
                button(p + vec2(5.0, 0.0), PointerButton::Middle, true),
            ]);
            // Physical mouse held prevents gesture.down on picture (mouse.held != 0),
            // so use trackpad-independent gesture cancel via release() too:
            h.touch(61, TouchPhase::Cancel, p);
            h.tick(vec![Event::PointerGone]);
            assert_h_clean(&h, "combined cancel + PointerGone");
            assert_clean_tap(&mut h);
        }
    }

    #[test]
    fn viewer_back_does_not_wipe_mouse_and_caller_release_clears_real_remote_input() {
        use crate::control::test_support::{active_mouse_input, drain};
        use std::sync::atomic::{AtomicU32, Ordering};

        let mut h = Harness::new(area(800.0, 360.0), true);
        let p = clean_point(h.screen, &h.state, &h.control);
        h.tick(vec![
            Event::PointerMoved(p),
            button(p, PointerButton::Primary, true),
            button(p, PointerButton::Middle, true),
        ]);
        assert_eq!(h.state.mouse.held, gesture::LEFT | 16);

        // Feed the press into a real RemoteInput and put both buttons on simulated wire.
        let mouse = active_mouse_input();
        let ledger = AtomicU32::new(0);
        let mut host = crate::control::test_support::WireHost::default();
        crate::control::send_mouse_actions(&mouse, &ledger, true, 0, &h.sent);
        drain(&mouse, &mut host);
        assert_eq!(host.mask, gesture::LEFT | 16);
        assert_eq!(ledger.load(Ordering::Relaxed), gesture::LEFT | 16);

        h.state.close_sheet();
        assert_eq!(
            h.state.mouse.held,
            gesture::LEFT | 16,
            "sheet close itself did not wipe held buttons"
        );
        let mut local = h.gesture.release();
        h.state.release_mouse(&mut local);
        // Gate closed (allow_remote=false): caller release still pierces real RemoteInput.
        crate::control::send_mouse_actions(&mouse, &ledger, false, 0, &local);
        drain(&mouse, &mut host);
        assert_eq!(
            host.mask, 0,
            "real RemoteInput wire mask cleared after back release"
        );
        assert_eq!(ledger.load(Ordering::Relaxed), 0);
        assert!(!mouse.owner_holds_buttons(1));
        assert_eq!(h.state.mouse.held, 0);
        assert_eq!(h.state.mouse.local, 0);
    }

    #[test]
    fn viewer_screen_input_gate_releases_when_grant_revoked_with_real_control_channel() {
        use crate::control::test_support::Session;
        use farwing_client_core::features::remote_input::MouseMode;

        let mut s = Session::new();
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut app = crate::ControllerApp::load(None);
        app.control = Some(s.channel.clone());
        app.screen = crate::Screen::Viewer;
        app.video_size = egui::vec2(1920.0, 1080.0);
        app.video_texture = Some(ctx.load_texture(
            "frame",
            egui::ColorImage::filled([16, 9], Color32::GRAY),
            Default::default(),
        ));
        app.remote_input_gate = crate::control::InputGateState {
            overlay_blocked: false,
            control_holding: true,
        };
        // Hold left drag in local gesture and on the real sender.
        let size = egui::vec2(640.0, 360.0);
        let now = std::time::Instant::now();
        app.gesture.down(5, pos2(200.0, 180.0), size, now);
        let down = app.gesture.moved(5, pos2(280.0, 180.0), size, now);
        s.channel.send_actions(&down);
        s.flush();
        assert_ne!(
            s.host.mask & gesture::LEFT,
            0,
            "precondition: LEFT held on wire"
        );

        // Frame 1 in viewer_screen with Holding+granted keeps gate steady (no spurious clear).
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 360.0),
                )),
                focused: true,
                ..Default::default()
            },
            |ui| app.viewer_screen(ui),
        );
        frame.textures_delta.clear();

        // Revoke grant: ui::viewer::Control::holding() flips -> remote_input_gate edge ->
        // app.release_remote_inputs() pierces ControlChannel gate and releases everything.
        s.grant_caps(&[]);
        let mut frame = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 360.0),
                )),
                focused: true,
                ..Default::default()
            },
            |ui| app.viewer_screen(ui),
        );
        frame.textures_delta.clear();
        assert_eq!(s.channel.held_mouse_buttons_mask(), 0);
        assert!(!s.mouse.owner_holds_buttons(1));
        assert!(app.gesture.local_contacts_empty());
        assert_eq!(
            s.mouse.mode(),
            MouseMode::Local,
            "gate release did not switch MouseMode to View"
        );
        s.flush();
        assert_eq!(
            s.host.mask, 0,
            "viewer_screen gate edge released wire buttons"
        );

        // Restore grant -> clean single tap through ControlChannel is a full pair.
        s.grant_caps(&[farwing_protocol::caps::CONTROL]);
        s.flush();
        s.host.clear_edges();
        s.channel.send_actions(&[LEFT_DOWN, LEFT_UP]);
        s.flush();
        assert_eq!(
            s.host.buttons,
            [(gesture::LEFT, true), (gesture::LEFT, false)]
        );
        assert_eq!(s.host.mask, 0);
    }

    struct SplitMix64(u64);

    impl SplitMix64 {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn chance(&mut self, pct: u64) -> bool {
            self.below(100) < pct
        }
        fn pos(&mut self, rect: Rect) -> Pos2 {
            pos2(
                rect.left() + self.below(10_001) as f32 / 10_000.0 * rect.width(),
                rect.top() + self.below(10_001) as f32 / 10_000.0 * rect.height(),
            )
        }
    }

    struct FuzzWorld {
        ctx: egui::Context,
        texture: egui::TextureHandle,
        screen: Rect,
        state: ViewerState,
        gesture: Gesture,
        trackpad: Trackpad,
        raw_ns: i64,
        control: Control,
        chrome: bool,
        chrome_hud: super::super::hud::Hud,
        focused: bool,
        overlay_blocked: bool,
        mirror: TouchMirror,
        active: std::collections::BTreeMap<u64, Pos2>,
        mouse: farwing_client_core::features::remote_input::RemoteInput,
        ledger: std::sync::atomic::AtomicU32,
        gate: crate::control::InputGateState,
        host: crate::control::test_support::WireHost,
    }

    impl FuzzWorld {
        fn new(screen: Rect) -> Self {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let texture = ctx.load_texture(
                "fuzz-desktop",
                egui::ColorImage::filled([16, 9], Color32::GRAY),
                Default::default(),
            );
            Self {
                ctx,
                texture,
                screen,
                state: ViewerState::default(),
                gesture: Gesture::default(),
                trackpad: Trackpad::default(),
                raw_ns: 5_000_000_000,
                control: Control {
                    state: ControlState::Holding,
                    ..Default::default()
                },
                chrome: true,
                chrome_hud: super::super::hud::Hud::showing(),
                focused: true,
                overlay_blocked: false,
                mirror: TouchMirror::default(),
                active: std::collections::BTreeMap::new(),
                mouse: crate::control::test_support::active_mouse_input(),
                ledger: std::sync::atomic::AtomicU32::new(0),
                gate: crate::control::InputGateState {
                    overlay_blocked: false,
                    control_holding: true,
                },
                host: crate::control::test_support::WireHost::default(),
            }
        }

        fn full_release(&mut self) {
            // Identical composition to ControllerApp::release_remote_inputs +
            // ControlChannel::release_remote_inputs (OWNER == 1).
            let mut local = self.gesture.release();
            local.extend(self.trackpad.release());
            self.state.release_mouse(&mut local);
            crate::control::release_remote_inputs_to(&self.mouse, &self.ledger, &local);
        }

        fn drain(&mut self) {
            crate::control::test_support::drain(&self.mouse, &mut self.host);
        }

        fn frame(&mut self, events: Vec<Event>, mut action: ViewerAction) -> bool {
            // Mirrors pages.rs::viewer_screen gate and picture arguments.
            // Returns whether the gate edge ran full_release (incl. pause_owner).
            let control_holding = self.control.holding();
            let gate_released = self.gate.update(crate::control::InputGateState {
                overlay_blocked: self.overlay_blocked,
                control_holding,
            });
            if gate_released {
                self.full_release();
            }
            let pass_gesture = !self.overlay_blocked;
            if !pass_gesture {
                let _ = self.trackpad.release();
            }
            let mut raw: Vec<trackpad::RawTouch> = Vec::new();
            for ev in &events {
                if let Event::Touch { id, phase, pos, .. } = ev {
                    let kind = match phase {
                        TouchPhase::Start => trackpad::RawKind::Down,
                        TouchPhase::Move => trackpad::RawKind::Move,
                        TouchPhase::End => trackpad::RawKind::Up,
                        TouchPhase::Cancel => trackpad::RawKind::Cancel,
                    };
                    self.raw_ns += 16_000_000;
                    raw.push(trackpad::RawTouch {
                        id: id.0,
                        kind,
                        px: *pos,
                        time_ns: self.raw_ns,
                    });
                }
            }
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                focused: self.focused,
                ..Default::default()
            };
            let mut tapped = false;
            let mut view_control = self.control.clone();
            view_control.mode = self.gesture.mode();
            let view_chrome = self.chrome;
            let allow_remote = control_holding && !self.overlay_blocked;
            let state = &mut self.state;
            let mut gesture = if pass_gesture {
                Some(&mut self.gesture)
            } else {
                None
            };
            let mut tp_arg = if pass_gesture {
                Some(&mut self.trackpad)
            } else {
                None
            };
            let mouse = &self.mouse;
            let ledger = &self.ledger;
            let texture = &self.texture;
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut view = viewer(view_control.clone());
                view.texture = Some(texture);
                view.chrome = view_chrome;
                picture(
                    ui,
                    state,
                    view,
                    &mut action,
                    &mut tapped,
                    gesture.as_deref_mut(),
                    tp_arg.as_deref_mut(),
                    &raw,
                    &mut |actions: &[Action]| {
                        crate::control::send_mouse_actions(mouse, ledger, allow_remote, 0, actions);
                    },
                );
            });
            output.textures_delta.clear();
            gate_released
        }

        fn assert_clean(&self, seed: u64, step: usize, op: u64, keys_released: bool) {
            let ctx = format!("seed={seed:#x} step={step} op={op}");
            assert_eq!(
                self.host.mask, 0,
                "{ctx}: simulated remote remote_held mask != 0"
            );
            if keys_released {
                assert!(
                    self.host.keys.is_empty(),
                    "{ctx}: wire keys held: {:?}",
                    self.host.keys
                );
            }
            assert_eq!(
                self.ledger.load(std::sync::atomic::Ordering::Relaxed),
                0,
                "{ctx}: held_mouse_buttons ledger != 0"
            );
            assert!(
                self.gesture.local_contacts_empty(),
                "{ctx}: local gesture contacts/press remain"
            );
            assert!(
                self.trackpad.local_contacts_empty(),
                "{ctx}: trackpad local contacts remain"
            );
            assert_eq!(self.state.mouse.held, 0, "{ctx}: viewer mouse.held != 0");
            assert_eq!(self.state.mouse.local, 0, "{ctx}: viewer mouse.local != 0");
            assert!(
                !self.mouse.owner_holds_buttons(1),
                "{ctx}: sender owner still holds buttons"
            );
        }

        fn recover_and_clean_tap(&mut self, seed: u64, step: usize) {
            self.control = Control {
                state: ControlState::Holding,
                granted: true,
                held_by: None,
                mode: self.gesture.mode(),
            };
            self.overlay_blocked = false;
            self.focused = true;
            self.chrome = true;
            self.chrome_hud.show();
            self.state.sheet = None;
            self.state.viewport.reset();
            self.active.clear();
            self.mirror = TouchMirror::default();
            self.full_release();
            self.gate = crate::control::InputGateState {
                overlay_blocked: false,
                control_holding: true,
            };
            self.drain();
            assert_eq!(
                self.mouse.mode(),
                farwing_client_core::features::remote_input::MouseMode::Local
            );
            assert!(
                !self.mouse.waiting_for_neutral(),
                "seeds {seed} step {step}: pause_owner kept neutral/mode"
            );

            self.host.clear_edges();
            assert_eq!(self.host.mask, 0);
            let tap_id = u64::MAX - 1;
            let p = clean_point(self.screen, &self.state, &self.control);
            let evs1 = self.mirror.touch(tap_id, TouchPhase::Start, p);
            self.frame(evs1, ViewerAction::default());
            let evs2 = self.mirror.touch(tap_id, TouchPhase::End, p);
            self.frame(evs2, ViewerAction::default());
            self.frame(vec![], ViewerAction::default());
            self.drain();
            assert_eq!(
                self.host.buttons,
                [(gesture::LEFT, true), (gesture::LEFT, false)],
                "seed={seed:#x} step={step}: clean single tap on wire is exactly one LEFT pair"
            );
            assert_eq!(
                self.host.mask, 0,
                "seed={seed:#x} step={step}: remote_held after clean tap"
            );
            assert!(
                self.gesture.local_contacts_empty(),
                "seed={seed:#x} step={step}: contacts after clean tap"
            );
        }

        fn random_pos(&mut self, rng: &mut SplitMix64) -> Pos2 {
            match rng.below(5) {
                0 => {
                    // HUD rail/tool area.
                    let tools = if self.control.holding() { 4 } else { 2 };
                    let layout = Layout::new(layout::Input {
                        area: self.screen,
                        size: vec2(1920.0, 1080.0),
                        chrome: self.chrome,
                        tools,
                        sheet: self.state.sheet,
                        sheet_height: 100.0,
                    });
                    if let Some(rail) = layout.rail {
                        return self_random_point_in(rng, rail);
                    }
                    self_random_point_in(rng, layout.area)
                }
                1 => {
                    // Letterbox black band edges (clamped into screen).
                    let fit = layout::picture_rect(self.screen, vec2(1920.0, 1080.0));
                    let edge = pos2(fit.center().x, fit.top() - 20.0);
                    let inside = egui::Rect::from_min_max(
                        self.screen.min + vec2(2.0, 2.0),
                        self.screen.max - vec2(2.0, 2.0),
                    );
                    let p = pos2(
                        edge.x.clamp(inside.left(), inside.right()),
                        edge.y.clamp(inside.top(), inside.bottom()),
                    );
                    p
                }
                2 => zoom_pill_rect(self.screen).center(),
                _ => rng.pos(self.screen.expand(20.0)),
            }
        }
    }

    fn self_random_point_in(rng: &mut SplitMix64, rect: Rect) -> Pos2 {
        rng.pos(rect)
    }

    #[test]
    fn random_interruption_fuzz_leaves_zero_remote_held_and_recovers_clean_tap() {
        let seeds = [
            1_u64,
            42,
            0xdead_beef,
            0x1234_5678_9abc_def0,
            0xfeed_face_cafe_babe,
            7,
            999_983,
            0x5555_aaaa_3333_cccc,
            0x0f1e_2d3c_4b5a_6978,
            314_159_265,
            0x9e37_79b9_7f4a_7c15,
            271_828_182,
        ];
        let screens = [area(411.0, 891.0), area(891.0, 411.0), area(800.0, 360.0)];
        const OWNER: u64 = 1;
        let key_a = crate::ui::keys::key(0x04);
        let key_ctrl = crate::ui::keys::usage::CTRL_LEFT;
        let egui_buttons = [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Extra1,
            PointerButton::Extra2,
        ];

        for (seed_index, &seed) in seeds.iter().enumerate() {
            let mut rng = SplitMix64(seed ^ 0xA5A5_5A5A_1234_5678);
            let mut world = FuzzWorld::new(screens[seed_index % screens.len()]);
            for step in 0..50_usize {
                let op = rng.below(22);
                let mut interrupt = false;
                let mut keys_released = false;
                match op {
                    // Random 1-5 finger touch batch with real egui-winit mirror sequence.
                    0..=5 => {
                        let mut events = Vec::new();
                        for _ in 0..1 + rng.below(4) {
                            let kind = rng.below(10);
                            if kind < 3 && world.active.len() < 5 {
                                let mut id = 1 + rng.below(8);
                                while world.active.contains_key(&id) {
                                    id = 1 + rng.below(8);
                                }
                                let p = world.random_pos(&mut rng);
                                world.active.insert(id, p);
                                events.extend(world.mirror.touch(id, TouchPhase::Start, p));
                            } else if !world.active.is_empty() && kind < 6 {
                                let ids: Vec<u64> = world.active.keys().copied().collect();
                                let id = ids[rng.below(ids.len() as u64) as usize];
                                let delta = vec2(
                                    (rng.below(41) as f32 - 20.0) * 2.0,
                                    (rng.below(41) as f32 - 20.0) * 2.0,
                                );
                                let base = world
                                    .active
                                    .get(&id)
                                    .copied()
                                    .unwrap_or_else(|| world.screen.center());
                                let p = base + delta;
                                world.active.insert(id, p);
                                events.extend(world.mirror.touch(id, TouchPhase::Move, p));
                            } else if !world.active.is_empty() && kind < 9 {
                                let ids: Vec<u64> = world.active.keys().copied().collect();
                                let id = ids[rng.below(ids.len() as u64) as usize];
                                let p = world
                                    .active
                                    .get(&id)
                                    .copied()
                                    .unwrap_or_else(|| world.screen.center());
                                world.active.remove(&id);
                                events.extend(world.mirror.touch(id, TouchPhase::End, p));
                            } else {
                                let id = 1 + rng.below(8);
                                let p = world
                                    .active
                                    .get(&id)
                                    .copied()
                                    .unwrap_or_else(|| world.random_pos(&mut rng));
                                world.active.remove(&id);
                                events.extend(world.mirror.touch(id, TouchPhase::Cancel, p));
                            }
                        }
                        keys_released |= world.frame(events, ViewerAction::default());
                    }
                    // Physical mouse 5 buttons, move, wheel and keys.
                    6..=9 => {
                        let mut events = Vec::new();
                        let p = world.random_pos(&mut rng);
                        events.push(Event::PointerMoved(p));
                        let mut released_mask = 0_u32;
                        for _ in 0..1 + rng.below(3) {
                            match rng.below(5) {
                                0 => {
                                    let idx = rng.below(5) as usize;
                                    events.push(button(p, egui_buttons[idx], true));
                                    released_mask &= ![1_u32, 2, 16, 32, 64][idx];
                                }
                                1 => {
                                    let idx = rng.below(5) as usize;
                                    events.push(button(p, egui_buttons[idx], false));
                                    released_mask |= [1_u32, 2, 16, 32, 64][idx];
                                }
                                2 => events.push(Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Line,
                                    delta: vec2(0.0, rng.below(5) as f32 - 2.0),
                                    phase: TouchPhase::Move,
                                    modifiers: egui::Modifiers::NONE,
                                }),
                                _ => events.push(Event::PointerMoved(p + vec2(8.0, -5.0))),
                            }
                        }
                        keys_released |= world.frame(events, ViewerAction::default());
                        for mask in [1_u32, 2, 16, 32, 64] {
                            if released_mask & mask != 0 {
                                assert_eq!(
                                    world.state.mouse.held & mask,
                                    0,
                                    "seed={seed:#x} step={step}: mouse.held bit {mask} cleared by last release"
                                );
                            }
                        }
                    }
                    // Random keyboard down/up through RemoteInput (pause_owner must release keys).
                    10 => {
                        let usage = if rng.chance(50) { key_a } else { key_ctrl };
                        if world.control.holding() && !world.overlay_blocked {
                            world.mouse.key(OWNER, usage, true);
                        }
                        keys_released |= world.frame(vec![], ViewerAction::default());
                    }
                    // Overlay flip (clipboard / drawing overlay): InputGateState edge.
                    11 => {
                        world.overlay_blocked = !world.overlay_blocked;
                        let gate_released = world.frame(vec![], ViewerAction::default());
                        assert!(gate_released, "overlay flip is always a gate edge");
                        interrupt = true;
                        keys_released = true;
                    }
                    // holding / granted / held_by / state changes.
                    12 => {
                        match rng.below(4) {
                            0 => world.control.state = ControlState::Viewing,
                            1 => world.control.state = ControlState::Holding,
                            2 => world.control.state = ControlState::Asking,
                            _ => world.control.state = ControlState::Holding,
                        }
                        if rng.chance(40) {
                            world.control.granted = !world.control.granted;
                        }
                        if rng.chance(35) {
                            world.control.held_by = if world.control.held_by.is_some() {
                                None
                            } else {
                                Some("peer".to_owned())
                            };
                        }
                        let gate_released = world.frame(vec![], ViewerAction::default());
                        interrupt = gate_released;
                        keys_released = gate_released;
                    }
                    // Mode toggle like pages.rs toggle_mode.
                    13 => {
                        world.full_release();
                        let next_mode = world.gesture.mode().other();
                        let extra = world.gesture.set_mode(next_mode);
                        if !extra.is_empty() {
                            crate::control::release_remote_inputs_to(
                                &world.mouse,
                                &world.ledger,
                                &extra,
                            );
                        }
                        interrupt = true;
                        keys_released = true;
                    }
                    // Zoom presets (Fit / Detail / Fine) through picture action.
                    14 => {
                        let mut action = ViewerAction::default();
                        action.zoom_preset = Some(match rng.below(3) {
                            0 => ZoomPreset::Fit,
                            1 => ZoomPreset::Detail,
                            _ => ZoomPreset::Fine,
                        });
                        keys_released = world.frame(vec![], action);
                        interrupt = true;
                    }
                    // Zoom reset pill click (sometimes force zoomed first).
                    15 => {
                        if rng.chance(80) {
                            world.state.viewport.set_zoom(
                                2.5,
                                world.screen.center(),
                                world.screen,
                                vec2(1920.0, 1080.0),
                            );
                        }
                        let pill_drawn = world.state.viewport.is_zoomed() && !world.overlay_blocked;
                        let pill = zoom_pill_rect(world.screen).center();
                        world.frame(
                            vec![
                                Event::PointerMoved(pill),
                                button(pill, PointerButton::Primary, true),
                            ],
                            ViewerAction::default(),
                        );
                        world.frame(
                            vec![button(pill, PointerButton::Primary, false)],
                            ViewerAction::default(),
                        );
                        world.frame(vec![], ViewerAction::default());
                        // Pill branch ran (reset zoom) -> it released both g and state.mouse.
                        interrupt = pill_drawn && !world.state.viewport.is_zoomed();
                    }
                    // WindowFocused(false): both picture-internal and app-level release.
                    16 => {
                        if rng.chance(50) {
                            world.focused = false;
                            world.frame(vec![Event::WindowFocused(false)], ViewerAction::default());
                        } else {
                            world.frame(vec![Event::WindowFocused(false)], ViewerAction::default());
                        }
                        world.full_release();
                        keys_released = true;
                        world.active.clear();
                        world.mirror = TouchMirror::default();
                        interrupt = true;
                    }
                    // interrupt flags (close/settings/reconnect/keyboard), sometimes gesture=None.
                    17 => {
                        if rng.chance(35) {
                            // Production gesture=None only happens through overlay gate.
                            world.overlay_blocked = true;
                        }
                        let mut action = ViewerAction::default();
                        match rng.below(4) {
                            0 => action.close = true,
                            1 => action.settings = true,
                            2 => action.reconnect = true,
                            _ => action.keyboard = true,
                        }
                        keys_released = world.frame(vec![], action);
                        interrupt = true;
                    }
                    // Simulated layered Back: drives the real pure compute_back matrix.
                    18 => {
                        let bs = crate::back::BackState {
                            screen: crate::Screen::Viewer,
                            clipboard_overlay: world.overlay_blocked,
                            viewer_sheet_open: world.state.has_open_sheet(),
                            zoomed: world.state.viewport.is_zoomed(),
                            hud_visible: world.chrome_hud.visible(),
                            gesture_unconfirmed: world.gesture.active(),
                            ..Default::default()
                        };
                        let decision = crate::back::compute_back(&bs);
                        match decision {
                            crate::back::BackAction::DismissClipboardOverlay => {
                                world.overlay_blocked = false;
                                world.full_release();
                            }
                            crate::back::BackAction::CloseViewerSheet => {
                                world.state.close_sheet();
                                world.chrome_hud.show();
                                world.chrome = true;
                                world.full_release();
                            }
                            crate::back::BackAction::CancelUnconfirmedGesture => {
                                world.full_release();
                            }
                            crate::back::BackAction::ResetZoom => {
                                world.state.reset_zoom();
                                world.chrome_hud.show();
                                world.chrome = true;
                                world.full_release();
                            }
                            crate::back::BackAction::ShowHud => {
                                world.chrome_hud.show();
                                world.chrome = true;
                                world.full_release();
                            }
                            crate::back::BackAction::HideHud => {
                                world.chrome_hud.hide();
                                world.chrome = false;
                                world.full_release();
                            }
                            _ => {
                                world.state.close_sheet();
                                world.full_release();
                            }
                        }
                        world.chrome = world.chrome_hud.visible();
                        interrupt = true;
                        keys_released = true;
                    }
                    // Direct set_holding flip (returns actions, must not drop them).
                    19 => {
                        let to = rng.chance(50);
                        let rel = world.gesture.set_holding(to);
                        crate::control::release_remote_inputs_to(&world.mouse, &world.ledger, &rel);
                        world.full_release();
                        interrupt = true;
                        keys_released = true;
                    }
                    // Pure local-only release path (still unions sender ledger + pause_owner).
                    20 => {
                        let mut local = world.gesture.release();
                        local.extend(world.trackpad.release());
                        world.state.release_mouse(&mut local);
                        crate::control::release_remote_inputs_to(
                            &world.mouse,
                            &world.ledger,
                            &local,
                        );
                        interrupt = true;
                        keys_released = true;
                    }
                    // Chrome HUD visibility toggle (releases when it closes an open sheet).
                    _ => {
                        let sheet_before = world.state.sheet;
                        world.chrome = !world.chrome;
                        let gate_released = world.frame(vec![], ViewerAction::default());
                        keys_released = gate_released;
                        interrupt = gate_released
                            || (sheet_before.is_some() && world.state.sheet.is_none());
                    }
                }

                world.drain();
                if interrupt {
                    world.assert_clean(seed, step, op, keys_released);
                    world.recover_and_clean_tap(seed, step);
                }
            }
        }
    }

    #[test]
    fn extra_ui_remote_bar_and_status_strip_rects_never_leak_to_remote() {
        let screen = area(891.0, 411.0);
        let hud = Layout::new(layout::Input {
            area: screen,
            size: vec2(1920.0, 1080.0),
            chrome: false,
            tools: 0,
            sheet: None,
            sheet_height: 0.0,
        });
        // Simulated bottom non-modal Java bar rect and egui status strip above it.
        let bar_rect = Rect::from_min_max(pos2(0.0, 700.0), pos2(411.0, 830.0));
        let strip_rect = Rect::from_min_max(pos2(8.0, 648.0), pos2(403.0, 696.0));
        let extra = [bar_rect, strip_rect];

        for start in [pos2(200.0, 760.0), pos2(200.0, 672.0)] {
            let mut g = Gesture::default();
            g.set_mode(gesture::Mode::Direct);
            let mut mouse = Mouse::default();
            let mut owners = BTreeMap::new();
            let t = |id: u64, phase, pos: Pos2| Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(id),
                phase,
                pos,
                force: None,
            };
            let out = drive(
                &[
                    t(1, TouchPhase::Start, start),
                    t(1, TouchPhase::Move, pos2(start.x + 40.0, start.y - 20.0)),
                    t(1, TouchPhase::End, pos2(start.x + 40.0, start.y - 20.0)),
                ],
                &mut g,
                &mut mouse,
                screen,
                screen,
                true,
                &hud,
                None,
                &extra,
                &mut owners,
                false,
            );
            assert_eq!(owners.get(&1), None, "owner cleaned on End");
            assert!(
                out.is_empty(),
                "touch starting inside bar/status strip produced remote actions: {out:?}"
            );
        }

        // Touch starting on canvas outside bar/strip still reaches remote in Direct mode.
        let mut g = Gesture::default();
        g.set_mode(gesture::Mode::Direct);
        let mut mouse = Mouse::default();
        let mut owners = BTreeMap::new();
        let canvas_pt = pos2(200.0, 300.0);
        let t = |id: u64, phase, pos: Pos2| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        };
        let out = drive(
            &[
                t(2, TouchPhase::Start, canvas_pt),
                t(2, TouchPhase::End, canvas_pt),
            ],
            &mut g,
            &mut mouse,
            screen,
            screen,
            true,
            &hud,
            None,
            &extra,
            &mut owners,
            false,
        );
        assert!(!out.is_empty(), "canvas tap must still reach remote host");
        assert_eq!(owners.get(&2), None);
    }

    #[test]
    fn touch_ownership_routes_hud_start_nowhere_and_cleans_on_up() {
        let screen = area(891.0, 411.0);
        let hud = Layout::new(layout::Input {
            area: screen,
            size: vec2(1920.0, 1080.0),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 0.0,
        });
        let mut g = Gesture::default();
        g.set_mode(gesture::Mode::Direct);
        let mut mouse = Mouse::default();
        let mut owners = BTreeMap::new();
        let rail = hud.rail.expect("rail").center();
        let remote = hud.target.center();
        let t = |id: u64, phase, pos: Pos2| Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        };

        // A) Finger starting on HUD is UiHud forever, never feeds remote, cleans on End.
        let out = drive(
            &[t(10, TouchPhase::Start, rail)],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert_eq!(owners.get(&10), Some(&TouchOwner::UiHud));
        assert!(
            !out.iter()
                .any(|a| matches!(a, Action::Button { down: true, .. }))
        );
        let out = drive(
            &[t(10, TouchPhase::Move, rail + vec2(160.0, 60.0))],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert!(
            out.is_empty(),
            "UiHud drag emits zero remote actions: {out:?}"
        );
        drive(
            &[t(10, TouchPhase::End, rail + vec2(160.0, 60.0))],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert!(owners.is_empty());

        // B) Touch starting while a physical mouse button is held is LocalViewport:
        // moves/ends do not release or move remote buttons.
        mouse.held = gesture::LEFT;
        drive(
            &[t(11, TouchPhase::Start, remote)],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert_eq!(owners.get(&11), Some(&TouchOwner::LocalViewport));
        let out = drive(
            &[t(11, TouchPhase::Move, remote + vec2(50.0, 0.0))],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert!(
            out.is_empty(),
            "LocalViewport touch emits nothing remote: {out:?}"
        );
        drive(
            &[t(11, TouchPhase::End, remote + vec2(50.0, 0.0))],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert!(owners.is_empty());
        assert_eq!(
            mouse.held,
            gesture::LEFT,
            "touch end never releases physical mouse button"
        );
        mouse.held = 0;

        // C) Canvas finger is Remote, Cancel removes ownership and contact cleanly.
        drive(
            &[t(12, TouchPhase::Start, remote)],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert_eq!(owners.get(&12), Some(&TouchOwner::Remote));
        drive(
            &[t(12, TouchPhase::Cancel, remote)],
            &mut g,
            &mut mouse,
            screen,
            hud.target,
            true,
            &hud,
            None,
            &[],
            &mut owners,
            false,
        );
        assert!(owners.is_empty());
        assert!(g.local_contacts_empty());
    }

    #[test]
    fn trackpad_hud_tap_triggers_tool_only_and_drag_keeps_interacting() {
        let screen = area(891.0, 411.0);
        let mut h = Harness::new(screen, true);
        h.gesture.set_mode(gesture::Mode::Trackpad);
        h.control.mode = gesture::Mode::Trackpad;
        h.tick(vec![]);
        // Tap the first rail tool (Operations) via touch: opens sheet, zero remote LEFT click.
        let layout = Layout::new(layout::Input {
            area: screen,
            size: vec2(1920.0, 1080.0),
            chrome: true,
            tools: 4,
            sheet: None,
            sheet_height: 0.0,
        });
        let rail_center = layout.tool(0, 4).center();
        h.touch(1, TouchPhase::Start, rail_center);
        h.touch(1, TouchPhase::End, rail_center);
        assert_eq!(h.state.sheet, Some(Sheet::Operations));
        assert!(
            !h.sent.iter().any(|a| matches!(
                a,
                Action::Button {
                    button: gesture::LEFT,
                    ..
                }
            )),
            "HUD touch never reaches trackpad left click: {:?}",
            h.sent
        );

        // Drag > 4s keeps interacting true (tool auto-hide held).
        let mut h2 = Harness::new(screen, true);
        h2.gesture.set_mode(gesture::Mode::Trackpad);
        h2.control.mode = gesture::Mode::Trackpad;
        let p = clean_point(screen, &h2.state, &h2.control);
        h2.touch(2, TouchPhase::Start, p);
        h2.touch(2, TouchPhase::Move, p + vec2(80.0, 20.0));
        let mut last = ViewerAction::default();
        for _ in 0..25 {
            last = h2.tick(vec![]);
        }
        assert!(
            last.interacting,
            "active trackpad contact keeps interacting"
        );
        h2.touch(2, TouchPhase::End, p + vec2(80.0, 20.0));
        assert_h_clean(&h2, "after long trackpad drag");
    }

    #[test]
    fn trackpad_mouse_pad_hit_excluded_and_buttons_work_without_passthrough() {
        let screen = area(891.0, 411.0);
        let mut h = Harness::new(screen, true);
        h.gesture.set_mode(gesture::Mode::Trackpad);
        h.control.mode = gesture::Mode::Trackpad;
        h.tick(vec![]);
        // Open via collapsed mouse_pad_id() button.
        let collapsed = mouse_pad_bounds(h.screen, false);
        h.pointer_click(collapsed.center());
        assert!(h.state.mouse_pad_open, "collapsed mouse pad opened");
        h.sent.clear();
        // Tap on a point inside expanded mouse pad but NOT on a button (container padding) sends nothing remote.
        let bounds = mouse_pad_bounds(h.screen, true);
        h.tap(pos2(bounds.left() + 2.0, bounds.top() + 2.0));
        assert!(
            h.sent.is_empty(),
            "touch inside mouse pad never leaks to canvas: {:?}",
            h.sent
        );

        // Click the Left button inside pad: exactly one left pair and pad stays open.
        let origin = bounds.min + vec2(6.0, 6.0);
        let left_btn = Rect::from_min_size(origin, vec2(52.0, 48.0));
        assert!(left_btn.width() >= 48.0 && left_btn.height() >= 48.0);
        h.tap(left_btn.center());
        assert_eq!(
            h.sent,
            vec![LEFT_DOWN, LEFT_UP],
            "mouse pad left click: {:?}",
            h.sent
        );
        assert!(h.state.mouse_pad_open);

        // Explicit hold toggles left down then left up.
        let hold_btn = Rect::from_min_size(origin + vec2(56.0, 0.0), vec2(52.0, 48.0));
        h.sent.clear();
        h.tap(hold_btn.center());
        assert_eq!(h.sent, vec![LEFT_DOWN]);
        assert!(h.state.pad_left_held);
        h.sent.clear();
        // Releasing via unified release_mouse (W-01 release path) also frees explicit hold.
        let mut rel = Vec::new();
        h.state.release_mouse(&mut rel);
        assert_eq!(rel, vec![LEFT_UP]);
        assert!(!h.state.pad_left_held);

        // Collapse via 收起 button.
        let collapse_btn = Rect::from_min_size(origin + vec2(56.0, 54.0), vec2(52.0, 48.0));
        h.pointer_click(collapse_btn.center());
        assert!(!h.state.mouse_pad_open);
        assert!(h.state.touch_owners.is_empty());
    }
}

#[cfg(test)]
mod w11_capsule_tests {
    use super::*;
    use crate::lifecycle_core::{
        CapsuleKind, CapsuleTapAction, CapsuleView, ViewerOrientationChoice,
    };

    fn sample_view(kind: CapsuleKind) -> CapsuleView {
        let (tap, reason_code) = match kind {
            CapsuleKind::Controlling => (CapsuleTapAction::SuspendControl, None),
            CapsuleKind::ViewOnly => (CapsuleTapAction::RequestControl, None),
            CapsuleKind::Requesting => (CapsuleTapAction::None, Some("asking_token")),
            CapsuleKind::Unavailable => (CapsuleTapAction::RetryRequest, Some("refused")),
        };
        CapsuleView {
            kind,
            tap,
            reason_code,
            detail: if kind == CapsuleKind::Unavailable {
                Some("他人持有控制权".to_owned())
            } else {
                None
            },
        }
    }

    #[test]
    fn capsule_regions_and_geometry_never_overlap_hud_across_sizes() {
        let picture_size = vec2(1920.0, 1080.0);
        for (w, h) in [(640.0, 360.0), (1080.0, 2400.0), (411.0, 891.0)] {
            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h));
            for chrome in [true, false] {
                for sheet in [None, Some(Sheet::Operations)] {
                    let mut hud = Layout::new_in_safe_area(
                        layout::Input {
                            area,
                            size: picture_size,
                            chrome,
                            tools: if chrome { 4 } else { 0 },
                            sheet,
                            sheet_height: 420.0,
                        },
                        area.shrink(4.0),
                    );
                    if chrome {
                        hud.readout = Some(Rect::from_min_size(
                            pos2(
                                hud.safe.left(),
                                hud.bar.map_or(hud.safe.top(), |b| b.bottom()) + 5.0,
                            ),
                            vec2(180.0, 60.0),
                        ));
                    }
                    let pad = Some(mouse_pad_bounds(hud.safe, false));
                    let pill = Some(zoom_pill_rect(hud.safe));
                    let cr = control_capsule_rect(&hud, pad, pill, vec2(216.0, 48.0));
                    hud.add_capsule(cr);

                    assert!((cr.height() - 48.0).abs() < 1e-3, "48dp height: {cr:?}");
                    assert!(cr.width() >= 48.0);
                    assert!(hud.regions().any(|r| r == cr), "capsule in regions()");
                    assert!(hud.contains(cr.center()), "capsule center owned by UI");
                    assert!(
                        hud.safe.contains(cr.min) && hud.safe.contains(cr.max),
                        "inside safe: {cr:?} in {}",
                        hud.safe
                    );
                    for r in [hud.bar, hud.rail, hud.handle, hud.sheet, hud.readout]
                        .into_iter()
                        .flatten()
                    {
                        assert!(
                            cr.intersect(r).area() <= 0.0,
                            "capsule {cr:?} overlaps hud part {r:?} on {w}x{h} chrome={chrome}"
                        );
                    }
                    if let Some(p) = pad {
                        assert!(cr.intersect(p).area() <= 0.0, "capsule overlaps mouse pad");
                    }
                    if let Some(p) = pill {
                        assert!(cr.intersect(p).area() <= 0.0, "capsule overlaps zoom pill");
                    }

                    // Touch start/move/end strictly inside capsule never drives remote.
                    let mut g = Gesture::default();
                    g.set_mode(gesture::Mode::Direct);
                    let _ = g.set_holding(true);
                    let mut mouse = Mouse::default();
                    let p = cr.center();
                    let touch = |phase| Event::Touch {
                        device_id: egui::TouchDeviceId(0),
                        id: egui::TouchId(7),
                        phase,
                        pos: p,
                        force: None,
                    };
                    let events = [
                        touch(TouchPhase::Start),
                        touch(TouchPhase::Move),
                        touch(TouchPhase::End),
                    ];
                    let mut owners = BTreeMap::new();
                    let out = super::drive(
                        &events,
                        &mut g,
                        &mut mouse,
                        hud.area,
                        hud.target,
                        true,
                        &hud,
                        None,
                        &[],
                        &mut owners,
                        false,
                    );
                    assert!(
                        out.is_empty(),
                        "capsule touch never emits remote actions: {out:?}"
                    );
                    assert!(!g.active(), "touch on capsule never starts canvas gesture");
                }
            }
        }
    }

    #[test]
    fn picture_w12_notice_and_clipboard_capsule_never_penetrate_remote() {
        use crate::ui::notices_ui::{
            ClipboardOverlayModel, ClipboardUiEvent, NoticeUiEvent, UiNoticeAction, UiNoticeItem,
            UiNoticeLevel, set_clipboard_overlay_model, set_notice_overlay_items,
        };
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        crate::native_fields::set_lang_en(&ctx, false);
        set_capsule_overlay(&ctx, None);

        let item = UiNoticeItem {
            id: 901,
            level: UiNoticeLevel::Warning,
            text: "W12测试通知主文案".to_owned(),
            detail: Some("raw detail".to_owned()),
            expanded: false,
            action: Some(UiNoticeAction::RetryScreen(7)),
            action_label: "W12通知动作钮",
            details_label: "详情",
            collapse_label: "收起",
            close_label: "关闭",
            level_label: "警告",
        };
        let clip = ClipboardOverlayModel {
            capsule: true,
            title: "剪贴板下载".to_owned(),
            capsule_text: "正在下载 45%".to_owned(),
            offer_summary: None,
            offer_lines: Vec::new(),
            show_progress: true,
            progress_frac: 0.45,
            progress_text: "45%".to_owned(),
            message_text: None,
            error_text: None,
            can_download: false,
            active_download: true,
            download_label: "下载",
            dismiss_offer_label: "忽略",
            pull_label: "拉取",
            minimize_label: "最小化",
            cancel_download_label: "取消下载",
            close_label: "关闭",
            expand_label: "展开详情",
            hint_text: "点击展开",
        };
        set_notice_overlay_items(&ctx, vec![item.clone()]);
        set_clipboard_overlay_model(&ctx, Some(clip.clone()));

        let size = vec2(800.0, 600.0);
        let mut state = ViewerState::default();
        let mut action = ViewerAction::default();
        let mut tapped = false;
        let mut gesture = Gesture::default();
        let mut sent = Vec::new();

        macro_rules! frame {
            ($evs:expr) => {
                run_picture(
                    &ctx,
                    size,
                    $evs,
                    &mut state,
                    &mut action,
                    &mut tapped,
                    &mut gesture,
                    &mut sent,
                )
            };
        }
        macro_rules! click_at {
            ($p:expr) => {{
                action.notice_events.clear();
                action.clipboard_events.clear();
                sent.clear();
                tapped = false;
                let p = $p;
                let btn = |pressed: bool| Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let _ = frame!(vec![Event::PointerMoved(p), btn(true)]);
                let _ = frame!(vec![btn(false), Event::PointerGone]);
            }};
        }

        let _ = frame!(vec![]);
        let out0 = frame!(vec![]);
        let c_action = find_text_rect(&out0, "W12通知动作钮")
            .expect("notice action label drawn")
            .center();
        click_at!(c_action);
        assert!(
            action.notice_events.iter().any(|e| matches!(
                e,
                NoticeUiEvent::RunAction(901, UiNoticeAction::RetryScreen(7))
            )),
            "action click reaches notice handler: {:?}",
            action.notice_events
        );
        assert!(
            sent.is_empty(),
            "notice button click never sends remote action"
        );
        assert!(!tapped, "notice button click never toggles HUD");
        assert!(
            !gesture.active(),
            "notice button click never starts gesture"
        );

        let out1 = frame!(vec![]);
        let c_detail = find_text_rect(&out1, "详情")
            .expect("detail button label drawn")
            .center();
        click_at!(c_detail);
        assert!(
            action
                .notice_events
                .iter()
                .any(|e| matches!(e, NoticeUiEvent::ToggleDetail(901))),
            "detail click emits ToggleDetail"
        );
        assert!(sent.is_empty() && !tapped);

        // Capsule body click: expands card, never touches canvas.
        set_notice_overlay_items(&ctx, Vec::new());
        let out2 = frame!(vec![]);
        let c_cap = find_text_rect(&out2, "正在下载 45%")
            .expect("capsule text drawn")
            .center();
        click_at!(c_cap);
        assert!(
            action
                .clipboard_events
                .iter()
                .any(|e| matches!(e, ClipboardUiEvent::ExpandCard)),
            "capsule body click emits ExpandCard: {:?}",
            action.clipboard_events
        );
        assert!(sent.is_empty(), "capsule click never sends remote action");
        assert!(!tapped, "capsule click never toggles HUD");
        assert!(!gesture.active());

        // Click on notice main text body (non-button card area) also never hits canvas.
        set_notice_overlay_items(&ctx, vec![item.clone()]);
        let _ = frame!(vec![]);
        let out4 = frame!(vec![]);
        let c_text = find_text_rect(&out4, "W12测试通知主文案")
            .expect("notice main text drawn")
            .center();
        click_at!(c_text);
        assert!(
            action.notice_events.is_empty(),
            "body click is not a button action"
        );
        assert!(
            sent.is_empty(),
            "notice card body click never penetrates to canvas"
        );
        assert!(!tapped && !gesture.active());

        set_notice_overlay_items(&ctx, Vec::new());
        set_clipboard_overlay_model(&ctx, None);
        set_capsule_overlay(&ctx, None);
    }

    fn walk_texts(sh: &egui::Shape, label: &str, out: &mut Vec<Rect>) {
        match sh {
            egui::Shape::Text(t) if t.galley.job.text.contains(label) => {
                out.push(t.visual_bounding_rect());
            }
            egui::Shape::Vec(v) => {
                for x in v {
                    walk_texts(x, label, out);
                }
            }
            _ => {}
        }
    }

    fn find_text_rect(out: &egui::FullOutput, label: &str) -> Option<Rect> {
        let mut found = Vec::new();
        for c in &out.shapes {
            walk_texts(&c.shape, label, &mut found);
        }
        found.into_iter().next()
    }

    fn run_picture(
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<Event>,
        state: &mut ViewerState,
        action: &mut ViewerAction,
        tapped: &mut bool,
        gesture: &mut Gesture,
        sent: &mut Vec<Action>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
            focused: true,
            events,
            ..Default::default()
        };
        ctx.set_pixels_per_point(1.0);
        let tex = ctx.load_texture(
            "w11-test-picture",
            egui::ColorImage::filled([8, 8], Color32::GRAY),
            egui::TextureOptions::LINEAR,
        );
        let mut out = ctx.run_ui(input, |ui| {
            let view = Picture {
                texture: Some(&tex),
                size: vec2(1920.0, 1080.0),
                connecting: false,
                status: "status",
                stats: "stats",
                summary: "summary",
                limit: "",
                held: Tier::High,
                typing: Typing::Direct,
                error: "",
                chrome: true,
                alias: "PC".to_owned(),
                control: Control {
                    state: ControlState::Viewing,
                    granted: true,
                    held_by: None,
                    mode: gesture::Mode::Direct,
                },
                zoom: 1.0,
                smart_gestures: true,
                two_finger_right: true,
                haptics: true,
                trackpad_sensitivity: 1.0,
                trackpad_natural_scroll: false,
                trackpad_accel: 1,
                latched: &[],
            };
            let mut send = |a: &[Action]| sent.extend_from_slice(a);
            picture(
                ui,
                state,
                view,
                action,
                tapped,
                Some(gesture),
                None,
                &[],
                &mut send,
            );
        });
        out.textures_delta.clear();
        out
    }

    #[test]
    fn picture_capsule_click_emits_capsule_tap_not_canvas_or_hud_toggle() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        crate::native_fields::set_lang_en(&ctx, false);
        let cv = sample_view(CapsuleKind::ViewOnly);
        set_capsule_overlay(&ctx, Some(cv.clone()));
        let size = vec2(640.0, 360.0);
        let mut state = ViewerState::default();
        let mut action = ViewerAction::default();
        let mut tapped = false;
        let mut gesture = Gesture::default();
        let mut sent = Vec::new();

        let _ = run_picture(
            &ctx,
            size,
            vec![],
            &mut state,
            &mut action,
            &mut tapped,
            &mut gesture,
            &mut sent,
        );
        let cr = last_capsule_rect(&ctx).expect("capsule drawn");
        let c = cr.center();
        let btn = |pressed: bool| Event::PointerButton {
            pos: c,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_picture(
            &ctx,
            size,
            vec![Event::PointerMoved(c), btn(true)],
            &mut state,
            &mut action,
            &mut tapped,
            &mut gesture,
            &mut sent,
        );
        let _ = run_picture(
            &ctx,
            size,
            vec![btn(false)],
            &mut state,
            &mut action,
            &mut tapped,
            &mut gesture,
            &mut sent,
        );
        assert_eq!(action.capsule_tap, Some(CapsuleTapAction::RequestControl));
        assert!(!tapped, "capsule click never toggles canvas HUD tap");
        assert!(sent.is_empty(), "capsule click never sends remote actions");
    }

    #[test]
    fn orientation_row_labels_bilingual_and_tap_sets_choice() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        crate::native_fields::set_lang_en(&ctx, false);
        set_capsule_overlay(&ctx, None);
        set_orientation_choice_for_ui(&ctx, ViewerOrientationChoice::FollowSystem);
        let size = vec2(411.0, 891.0);
        for (lang_en, label, expected) in [
            (false, "锁定横屏", ViewerOrientationChoice::Landscape),
            (true, "Portrait", ViewerOrientationChoice::Portrait),
        ] {
            crate::native_fields::set_lang_en(&ctx, lang_en);
            let mut state = ViewerState::default();
            state.set_sheet_for_test(Some(Sheet::Operations));
            let mut action = ViewerAction::default();
            let mut tapped = false;
            let mut gesture = Gesture::default();
            let mut sent = Vec::new();
            let out0 = run_picture(
                &ctx,
                size,
                vec![],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            let r = find_text_rect(&out0, label).unwrap_or_else(|| {
                let mut all = Vec::new();
                fn dump(sh: &egui::Shape, out: &mut Vec<String>) {
                    match sh {
                        egui::Shape::Text(t) => out.push(format!(
                            "{:?}@{:?}",
                            t.galley.job.text,
                            t.visual_bounding_rect().center()
                        )),
                        egui::Shape::Vec(v) => {
                            for x in v {
                                dump(x, out);
                            }
                        }
                        _ => {}
                    }
                }
                for c in &out0.shapes {
                    dump(&c.shape, &mut all);
                }
                panic!(
                    "label {label} not drawn; state.sheet={:?} all texts: {all:?}",
                    state.sheet
                );
            });
            let pos = r.center();
            let btn = |pressed: bool| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            // Keep choice published like pages.rs does between frames.
            set_orientation_choice_for_ui(&ctx, ViewerOrientationChoice::FollowSystem);
            let _ = run_picture(
                &ctx,
                size,
                vec![Event::PointerMoved(pos), btn(true)],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            set_orientation_choice_for_ui(&ctx, ViewerOrientationChoice::FollowSystem);
            let _ = run_picture(
                &ctx,
                size,
                vec![btn(false)],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            assert_eq!(action.orientation_choice, Some(expected), "label {label}");
            assert!(sent.is_empty(), "orientation row tap never reaches remote");
        }
        // Pure label sanity: all four kinds map to non-empty readable strings.
        for kind in [
            CapsuleKind::Controlling,
            CapsuleKind::ViewOnly,
            CapsuleKind::Requesting,
            CapsuleKind::Unavailable,
        ] {
            assert!(!capsule_label(&sample_view(kind), false).is_empty());
            assert!(!capsule_label(&sample_view(kind), true).is_empty());
        }
    }

    #[test]
    fn w14_transfer_badge_avoids_all_overlays_and_never_penetrates_remote() {
        use crate::ui::notices_ui::{
            ClipboardOverlayModel, UiNoticeAction, UiNoticeItem, UiNoticeLevel,
            clipboard_overlay_rect, set_clipboard_overlay_model, set_notice_overlay_items,
        };

        for (w, h) in [(640.0, 360.0), (1080.0, 2400.0)] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            ctx.set_pixels_per_point(1.0);

            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h));
            let mut hud = Layout::new_in_safe_area(
                layout::Input {
                    area,
                    size: vec2(1920.0, 1080.0),
                    chrome: true,
                    tools: 4,
                    sheet: None,
                    sheet_height: 420.0,
                },
                area.shrink(8.0),
            );
            hud.readout = Some(Rect::from_min_size(
                pos2(
                    hud.safe.left(),
                    hud.bar.map_or(hud.safe.top(), |b| b.bottom()) + 5.0,
                ),
                vec2(180.0, 60.0),
            ));
            let pad = Some(mouse_pad_bounds(hud.safe, false));
            let pill = Some(zoom_pill_rect(hud.safe));
            let cr = control_capsule_rect(&hud, pad, pill, vec2(216.0, 48.0));
            hud.add_capsule(cr);

            let audio_items = viewer_audio_badges(&AudioBadgesInput {
                mic_on: true,
                mic_starting: false,
                mic_waiting_perm: false,
                muted: true,
                zh: true,
            });
            let audio_rects = viewer_audio_badge_rects(&hud, pad, pill, &[], &audio_items);
            for r in &audio_rects {
                hud.add_capsule(*r);
            }

            let clip_model = ClipboardOverlayModel {
                capsule: true,
                title: "剪贴板下载".to_owned(),
                capsule_text: "正在下载 45%".to_owned(),
                offer_summary: None,
                offer_lines: Vec::new(),
                show_progress: true,
                progress_frac: 0.45,
                progress_text: "45%".to_owned(),
                message_text: None,
                error_text: None,
                can_download: false,
                active_download: true,
                download_label: "下载",
                dismiss_offer_label: "忽略",
                pull_label: "拉取",
                minimize_label: "最小化",
                cancel_download_label: "取消下载",
                close_label: "关闭",
                expand_label: "展开详情",
                hint_text: "点击展开",
            };
            let clip_r = clipboard_overlay_rect(&hud, pad, pill, &[], &clip_model);
            hud.add_capsule(clip_r);

            let notice_item = UiNoticeItem {
                id: 77,
                level: UiNoticeLevel::Warning,
                text: "W12测试通知主文案".to_owned(),
                detail: None,
                expanded: false,
                action: Some(UiNoticeAction::OpenTransferList),
                action_label: "打开",
                details_label: "详情",
                collapse_label: "收起",
                close_label: "关闭",
                level_label: "警告",
            };
            let notice_rects = crate::ui::notices_ui::viewer_notice_rects(
                &hud,
                pad,
                pill,
                &[],
                std::slice::from_ref(&notice_item),
            );
            for r in &notice_rects {
                hud.add_capsule(*r);
            }

            let prior: Vec<Rect> = hud.regions().collect();
            let input = TransferBadgeInput {
                active: 3,
                zh: true,
            };
            let tr = viewer_transfer_badge_rect(&hud, pad, pill, &[], &input)
                .expect("transfer badge placed on non-crowded safe area");
            assert!((tr.height() - 48.0).abs() < 0.01 && tr.width() >= 48.0);
            assert!(hud.safe.contains(tr.min) && hud.safe.contains(tr.max));
            hud.add_capsule(tr);
            assert!(
                hud.regions().any(|r| r == tr),
                "registered in Layout capsules"
            );
            assert!(hud.contains(tr.center()), "badge center owned by UI/hud");

            for other in prior.iter().copied().chain(pad).chain(pill) {
                if !other.is_positive() {
                    continue;
                }
                assert!(
                    tr.intersect(other).area() <= 0.0,
                    "no overlap {tr:?} vs {other:?} on {w}x{h}"
                );
            }
            // On a clean HUD (no other floating overlays), separation must be >=8dp everywhere.
            let clean_hud = Layout::new_in_safe_area(
                layout::Input {
                    area,
                    size: vec2(1920.0, 1080.0),
                    chrome: true,
                    tools: 4,
                    sheet: None,
                    sheet_height: 420.0,
                },
                area.shrink(8.0),
            );
            let clean_tr = viewer_transfer_badge_rect(&clean_hud, None, None, &[], &input)
                .expect("clean hud badge placed");
            for r in clean_hud.regions() {
                assert!(clean_tr.intersect(r).area() <= 0.0);
                let gx = (r.left() - clean_tr.right()).max(clean_tr.left() - r.right());
                let gy = (r.top() - clean_tr.bottom()).max(clean_tr.top() - r.bottom());
                assert!(
                    gx >= 8.0 - 0.01 || gy >= 8.0 - 0.01,
                    "clean HUD >=8dp gap: {clean_tr:?} vs {r:?}"
                );
            }

            let mut g = Gesture::default();
            g.set_mode(gesture::Mode::Direct);
            let _ = g.set_holding(true);
            let mut mouse = Mouse::default();
            let p = tr.center();
            let touch = |phase| Event::Touch {
                device_id: egui::TouchDeviceId(0),
                id: egui::TouchId(7),
                phase,
                pos: p,
                force: None,
            };
            let events = [
                touch(TouchPhase::Start),
                touch(TouchPhase::Move),
                touch(TouchPhase::End),
            ];
            let mut owners = BTreeMap::new();
            let drive_pad: Vec<Rect> = pad.into_iter().collect();
            let out = super::drive(
                &events,
                &mut g,
                &mut mouse,
                hud.area,
                hud.target,
                true,
                &hud,
                pill,
                &drive_pad,
                &mut owners,
                false,
            );
            assert!(
                out.is_empty(),
                "badge touch never emits remote drive: {out:?}"
            );
            assert!(!g.active(), "badge touch never starts canvas gesture");

            set_capsule_overlay(&ctx, None);
            set_notice_overlay_items(&ctx, Vec::new());
            set_clipboard_overlay_model(&ctx, None);
            set_transfer_badge_input(&ctx, input);

            let mut state = ViewerState::default();
            let mut gesture = Gesture::default();
            let mut sent = Vec::new();
            let mut tapped = false;
            for _ in 0..3 {
                let mut action = ViewerAction::default();
                let _ = run_picture(
                    &ctx,
                    vec2(w, h),
                    Vec::new(),
                    &mut state,
                    &mut action,
                    &mut tapped,
                    &mut gesture,
                    &mut sent,
                );
            }
            let brect = ctx
                .read_response(egui::Id::new("viewer-transfer-badge"))
                .expect("transfer badge interact registered")
                .rect;
            let p = brect.center();
            sent.clear();
            tapped = false;
            let mut action = ViewerAction::default();
            let _ = run_picture(
                &ctx,
                vec2(w, h),
                vec![Event::PointerMoved(p)],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            let _ = run_picture(
                &ctx,
                vec2(w, h),
                vec![Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            let _ = run_picture(
                &ctx,
                vec2(w, h),
                vec![Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                &mut state,
                &mut action,
                &mut tapped,
                &mut gesture,
                &mut sent,
            );
            assert!(
                action.transfer_badge_tap,
                "badge tap flag set on pointer click"
            );
            assert!(
                sent.is_empty(),
                "badge click never sends remote actions: {sent:?}"
            );
            assert!(!tapped, "badge click never toggles HUD");
            assert!(!gesture.active(), "badge click never starts remote gesture");
            set_transfer_badge_input(&ctx, TransferBadgeInput::default());
        }
    }
}

#[cfg(test)]
mod w13_viewer_tests {
    use super::*;
    use crate::metrics::{rects_meet_gap, target_meets_minimum};

    fn pic<'a>(holding: bool, tex: Option<&'a egui::TextureHandle>) -> Picture<'a> {
        Picture {
            texture: tex,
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
            control: Control {
                state: if holding {
                    ControlState::Holding
                } else {
                    ControlState::Viewing
                },
                granted: true,
                held_by: None,
                mode: gesture::Mode::Direct,
            },
            zoom: 1.0,
            smart_gestures: true,
            two_finger_right: true,
            haptics: false,
            trackpad_sensitivity: 1.0,
            trackpad_natural_scroll: false,
            trackpad_accel: 1,
            latched: &[],
        }
    }

    fn run_pic(
        ctx: &egui::Context,
        state: &mut ViewerState,
        holding: bool,
        tex: Option<&egui::TextureHandle>,
        action: &mut ViewerAction,
        tapped: &mut bool,
        events: Vec<Event>,
        size: Vec2,
        mut gesture: Option<&mut Gesture>,
        sent: &mut Vec<Action>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            focused: true,
            events,
            ..Default::default()
        };
        let mut send = |a: &[Action]| sent.extend_from_slice(a);
        let mut out = ctx.run_ui(input, |ui| {
            let v = pic(holding, tex);
            picture(
                ui,
                state,
                v,
                action,
                tapped,
                gesture.as_deref_mut(),
                None,
                &[],
                &mut send,
            );
        });
        out.textures_delta.clear();
        out
    }

    fn button_ev(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn sample_notice() -> crate::ui::notices_ui::UiNoticeItem {
        use crate::ui::notices_ui::{UiNoticeAction, UiNoticeItem, UiNoticeLevel};
        UiNoticeItem {
            id: 99,
            level: UiNoticeLevel::Info,
            text: "通知卡片测试".to_owned(),
            detail: None,
            expanded: false,
            action: Some(UiNoticeAction::RetryMic),
            action_label: "重试",
            details_label: "详情",
            collapse_label: "收起",
            close_label: "关闭",
            level_label: "提示",
        }
    }

    #[test]
    fn audio_badges_geometry_and_avoidance_across_sizes() {
        for (w, h) in [(640.0, 360.0), (360.0, 640.0), (1080.0, 2400.0)] {
            let ctx = egui::Context::default();
            theme::configure(&ctx);
            let size = vec2(w, h);
            set_capsule_overlay(
                &ctx,
                Some(CapsuleView {
                    kind: CapsuleKind::ViewOnly,
                    tap: CapsuleTapAction::None,
                    reason_code: None,
                    detail: None,
                }),
            );
            crate::ui::notices_ui::set_notice_overlay_items(&ctx, vec![sample_notice()]);
            set_audio_badges_input(
                &ctx,
                AudioBadgesInput {
                    mic_on: true,
                    mic_starting: false,
                    mic_waiting_perm: false,
                    muted: true,
                    zh: true,
                },
            );
            let mut state = ViewerState::default();
            let mut action = ViewerAction::default();
            let mut tapped = false;
            let mut sent = Vec::new();
            for _ in 0..3 {
                let _ = run_pic(
                    &ctx,
                    &mut state,
                    false,
                    None,
                    &mut action,
                    &mut tapped,
                    vec![],
                    size,
                    None,
                    &mut sent,
                );
            }
            let badges = last_audio_badge_rects(&ctx);
            assert!(!badges.is_empty(), "at least one badge placed at {w}x{h}");
            let avoid = last_audio_badge_avoid_rects(&ctx);
            for (i, b) in badges.iter().enumerate() {
                assert!(
                    target_meets_minimum(b.width(), b.height(), false),
                    "badge {b:?}"
                );
                for (j, b2) in badges.iter().enumerate().skip(i + 1) {
                    assert!(
                        rects_meet_gap(
                            b.left(),
                            b.top(),
                            b.right(),
                            b.bottom(),
                            b2.left(),
                            b2.top(),
                            b2.right(),
                            b2.bottom(),
                            8.0
                        ),
                        "badges too close: {b:?} vs {b2:?}"
                    );
                }
                for o in &avoid {
                    if !o.is_positive() {
                        continue;
                    }
                    assert!(
                        rects_meet_gap(
                            b.left(),
                            b.top(),
                            b.right(),
                            b.bottom(),
                            o.left(),
                            o.top(),
                            o.right(),
                            o.bottom(),
                            8.0
                        ),
                        "badge {b:?} closer than 8dp to HUD/capsule/notice {o:?} at {w}x{h}"
                    );
                }
            }

            // Clean viewer (no notice card): both mic and muted badges fit on phone sizes.
            if w >= 1080.0 || h >= 640.0 {
                crate::ui::notices_ui::set_notice_overlay_items(&ctx, vec![]);
                let mut s2 = ViewerState::default();
                for _ in 0..2 {
                    let mut a2 = ViewerAction::default();
                    let mut t2 = false;
                    let _ = run_pic(
                        &ctx,
                        &mut s2,
                        false,
                        None,
                        &mut a2,
                        &mut t2,
                        vec![],
                        size,
                        None,
                        &mut Vec::new(),
                    );
                }
                let b2 = last_audio_badge_rects(&ctx);
                assert_eq!(
                    b2.len(),
                    2,
                    "mic + muted badges both placed on clean {w}x{h}"
                );
                assert!(b2[0] != b2[1]);
            }
        }
    }

    #[test]
    fn audio_badge_tap_emits_action_without_remote_passthrough() {
        let size = vec2(640.0, 360.0);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let tex = ctx.load_texture(
            "w13-badge-test",
            egui::ColorImage::filled([32, 32], Color32::GRAY),
            egui::TextureOptions::LINEAR,
        );
        set_audio_badges_input(
            &ctx,
            AudioBadgesInput {
                mic_on: true,
                mic_starting: false,
                mic_waiting_perm: false,
                muted: false,
                zh: true,
            },
        );
        let view = pic(true, Some(&tex));
        let mut state = ViewerState::default();
        let mut gesture = Gesture::default();
        for _ in 0..3 {
            let mut a = ViewerAction::default();
            let mut t = false;
            let _ = run_pic(
                &ctx,
                &mut state,
                true,
                Some(&tex),
                &mut a,
                &mut t,
                vec![],
                size,
                Some(&mut gesture),
                &mut Vec::new(),
            );
        }
        let badges = last_audio_badge_rects(&ctx);
        assert!(!badges.is_empty());
        let pos = badges[0].center();

        let mut action = ViewerAction::default();
        let mut tapped = false;
        let mut sent = Vec::new();
        let _ = run_pic(
            &ctx,
            &mut state,
            true,
            Some(&tex),
            &mut action,
            &mut tapped,
            vec![Event::PointerMoved(pos)],
            size,
            Some(&mut gesture),
            &mut sent,
        );
        let _ = run_pic(
            &ctx,
            &mut state,
            true,
            Some(&tex),
            &mut action,
            &mut tapped,
            vec![button_ev(pos, true)],
            size,
            Some(&mut gesture),
            &mut sent,
        );
        let _ = run_pic(
            &ctx,
            &mut state,
            true,
            Some(&tex),
            &mut action,
            &mut tapped,
            vec![button_ev(pos, false)],
            size,
            Some(&mut gesture),
            &mut sent,
        );

        assert_eq!(
            action.audio_badge_events,
            vec![AudioBadgeAction::ToggleMic],
            "tap on mic badge emits ToggleMic"
        );
        assert!(!tapped, "badge tap must not count as picture tap");
        assert!(
            !sent
                .iter()
                .any(|a| matches!(a, Action::Button { down: true, .. })),
            "badge tap must not reach remote desktop buttons: {sent:?}"
        );
    }

    #[test]
    fn shortcut_chips_three_columns_and_chip_text_never_overflows() {
        assert_eq!(KEY_COLUMNS, 3);
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut chip_rects = Vec::new();
        for _ in 0..2 {
            chip_rects.clear();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(250.0, 200.0))),
                focused: true,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(layout::GAP);
                let rects: Vec<Rect> = row_rects(ui, KEY_COLUMNS).collect();
                chip_rects = rects.clone();
                for (i, r) in rects.iter().enumerate() {
                    let label = if i == 0 {
                        "超级长的快捷键标签用来验证截断不会溢出格子"
                    } else {
                        "Esc"
                    };
                    let _ = chip(ui, *r, label, i == 0, pal().text);
                }
            });
            out.textures_delta.clear();
            assert_eq!(chip_rects.len(), 3);
            for r in &chip_rects {
                assert!((r.height() - layout::ROW).abs() < 0.01);
                assert!(
                    r.height() >= 48.0 && r.width() >= 48.0,
                    "chip too small: {r:?}"
                );
            }
            for i in 0..chip_rects.len() {
                for j in (i + 1)..chip_rects.len() {
                    let a = chip_rects[i];
                    let b = chip_rects[j];
                    assert!(rects_meet_gap(
                        a.left(),
                        a.top(),
                        a.right(),
                        a.bottom(),
                        b.left(),
                        b.top(),
                        b.right(),
                        b.bottom(),
                        8.0
                    ));
                }
            }
            // Collect text galley rects and assert each stays inside its chip rect.
            fn collect_texts(s: &egui::Shape, v: &mut Vec<(Pos2, Vec2)>) {
                match s {
                    egui::Shape::Vec(items) => {
                        for i in items {
                            collect_texts(i, v);
                        }
                    }
                    egui::Shape::Text(t) => v.push((t.pos, t.galley.size())),
                    _ => {}
                }
            }
            let mut ts = Vec::new();
            for c in &out.shapes {
                collect_texts(&c.shape, &mut ts);
            }
            assert_eq!(
                ts.len(),
                3,
                "only the 3 chip labels draw text (no duplicate-Id warnings)"
            );
            let mut long_checked = false;
            for (pos, gsize) in ts {
                let tr = Rect::from_min_size(pos, gsize);
                let containing = chip_rects.iter().find(|r| r.contains(tr.center()));
                if let Some(cr) = containing {
                    assert!(
                        tr.left() >= cr.left() - 0.5 && tr.right() <= cr.right() + 0.5,
                        "chip text rect {tr:?} overflows chip {cr:?}"
                    );
                    long_checked = true;
                }
            }
            assert!(long_checked, "text galley checked");
        }
    }
}
