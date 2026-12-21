//! Fullscreen chrome floats over video; it never changes the video/input geometry.
use crate::theme;
use std::time::{Duration, Instant};

const AUTO_COLLAPSE: Duration = Duration::from_millis(1500);
const ENTRY_HINT: Duration = Duration::from_secs(7);

pub struct Toolbar<'a> {
    pub relative_mouse: bool,
    pub menu_open: bool,
    pub pending: bool,
    pub handle_label: &'a str,
}

#[derive(Default)]
pub struct FullscreenChrome {
    active: bool,
    expanded: bool,
    last_used: Option<Instant>,
    hint_until: Option<Instant>,
    rect: Option<egui::Rect>,
}

impl FullscreenChrome {
    pub fn menu_inset(&self, ctx: &egui::Context) -> f32 {
        if self.active {
            (ctx.content_rect().width() - floating_width(ctx)) / 2.0
        } else {
            0.0
        }
    }

    pub fn sync(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        *self = Self {
            active,
            ..Self::default()
        };
        if active {
            self.expanded = true;
            self.last_used = Some(Instant::now());
            self.hint_until = Some(Instant::now() + ENTRY_HINT);
        }
    }

    pub fn owns_pointer(&self, ctx: &egui::Context, relative: bool) -> bool {
        // Game input keeps its locked cursor. The existing release-control
        // shortcut makes this UI reachable without changing fullscreen state.
        self.active
            && !relative
            && self.rect.is_some_and(|rect| {
                ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| rect.contains(p)))
            })
    }

    fn update_visibility(&mut self, now: Instant, busy: bool) -> Option<Duration> {
        if busy {
            self.last_used = Some(now);
        } else if self.expanded {
            let elapsed = now.saturating_duration_since(self.last_used.unwrap_or(now));
            if elapsed >= AUTO_COLLAPSE {
                self.expanded = false;
            } else {
                return Some(AUTO_COLLAPSE - elapsed);
            }
        }
        None
    }

    pub fn show<R: Default>(
        &mut self,
        ctx: &egui::Context,
        toolbar: Toolbar<'_>,
        hint: impl FnOnce() -> String,
        draw: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let now = Instant::now();
        let hovering = self.owns_pointer(ctx, toolbar.relative_mouse);
        let menu_open = toolbar.menu_open || ctx.any_popup_open();
        let busy = menu_open || toolbar.pending || ctx.input(|i| i.pointer.any_down());
        if let Some(remaining) = self.update_visibility(now, hovering || busy) {
            ctx.request_repaint_after(remaining);
        }
        let mut action = R::default();
        let width = floating_width(ctx);
        let surface_width = if self.expanded {
            width + 2.0 // popup frame stroke
        } else {
            theme::VIEWER_FULLSCREEN_HANDLE_HIT_SIZE.x
        };
        // Separate area sizes and an explicit position avoid a one-frame jump
        // when switching between the narrow handle and the full toolbar.
        let response = egui::Area::new(egui::Id::new(("viewer-fullscreen-toolbar", self.expanded)))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(
                ctx.content_rect().center().x - surface_width / 2.0,
                ctx.content_rect().top(),
            ))
            .movable(false)
            .show(ctx, |ui| {
                if self.expanded {
                    egui::Frame::popup(ui.style())
                        .fill(theme::BG)
                        .corner_radius(theme::PANEL_RADIUS)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            ui.set_width(width - 16.0);
                            action = draw(ui);
                        });
                } else {
                    let (expand, hit_rect) =
                        super::viewer_fullscreen_handle(ui, toolbar.handle_label);
                    // egui's nearest-widget hit tolerance must not enlarge the
                    // explicitly narrow top-edge activation strip.
                    let inside =
                        ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| hit_rect.contains(p)));
                    if !toolbar.relative_mouse && inside && (expand.hovered() || expand.clicked()) {
                        self.expanded = true;
                        self.last_used = Some(now);
                        ctx.request_repaint();
                    }
                }
            });
        self.rect = Some(response.response.rect);
        if let Some(until) = self.hint_until.filter(|until| now < *until && !menu_open) {
            show_hint(ctx, response.response.rect.bottom() + 12.0, hint());
            ctx.request_repaint_after(until.saturating_duration_since(now));
        }
        action
    }
}

fn floating_width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 24.0).clamp(32.0, theme::VIEWER_FLOATING_WIDTH)
}

fn show_hint(ctx: &egui::Context, top: f32, text: String) {
    // Paint only: this reminder must never intercept desktop input or focus.
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("viewer-fullscreen-hint"),
    ));
    let galley = painter.layout(
        text,
        egui::FontId::proportional(theme::SMALL),
        theme::TEXT,
        (ctx.content_rect().width() - 48.0).max(1.0),
    );
    let rect = egui::Rect::from_min_size(
        egui::pos2(
            ctx.content_rect().center().x - galley.size().x / 2.0 - 12.0,
            top,
        ),
        galley.size() + egui::vec2(24.0, 16.0),
    );
    painter.rect_filled(rect, theme::PANEL_RADIUS, theme::VIEWER_SCRIM);
    painter.galley(rect.min + egui::vec2(12.0, 8.0), galley, theme::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_toolbar_collapses_and_only_the_unlocked_pointer_reopens_it() {
        use egui::{Event, Pos2, RawInput, Rect, vec2};
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let mut chrome = FullscreenChrome::default();
        chrome.sync(true);
        let frame = |chrome: &mut FullscreenChrome, relative_mouse, events| {
            let mut visible = false;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 600.))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |_| {
                visible = chrome.show(
                    &ctx,
                    Toolbar {
                        relative_mouse,
                        menu_open: false,
                        pending: false,
                        handle_label: "Show",
                    },
                    String::new,
                    |ui| {
                        ui.label("Viewer");
                        true
                    },
                );
            });
            output.textures_delta.clear();
            visible
        };
        assert!(frame(&mut chrome, false, vec![]));
        chrome.last_used = Some(Instant::now() - AUTO_COLLAPSE);
        assert!(!frame(&mut chrome, false, vec![]));
        assert!(!frame(&mut chrome, false, vec![]));
        let handle = chrome.rect.unwrap().center();
        assert!(!frame(&mut chrome, true, vec![Event::PointerMoved(handle)]));
        assert!(!chrome.expanded);
        frame(&mut chrome, false, vec![Event::PointerMoved(handle)]);
        assert!(frame(&mut chrome, false, vec![]));
    }

    #[test]
    fn activity_delays_collapse_and_leaving_fullscreen_clears_the_hint() {
        let mut chrome = FullscreenChrome::default();
        chrome.sync(true);
        let entered = chrome.last_used.unwrap();
        assert!(chrome.expanded);
        assert!(chrome.hint_until.is_some());
        let active = entered + Duration::from_secs(1);
        assert_eq!(chrome.update_visibility(active, true), None);
        chrome.sync(true);
        assert_eq!(
            chrome.update_visibility(active + Duration::from_secs(1), false),
            Some(Duration::from_millis(500))
        );
        assert!(chrome.expanded);
        assert_eq!(
            chrome.update_visibility(active + AUTO_COLLAPSE, false),
            None
        );
        assert!(!chrome.expanded);
        chrome.sync(false);
        assert!(chrome.hint_until.is_none());
        assert!(chrome.last_used.is_none());
    }
}
