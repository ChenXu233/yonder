//! The device center's line icons, drawn as vectors so they stay sharp at
//! any density. Same shapes as `src/ui/center_icon.rs` on the desktop.

use crate::ui::theme::pal;
use egui::{Color32, Painter, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

use super::theme::ICON_STROKE;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Monitor,
    Refresh,
    Logout,
    Server,
    /// An exclamation in a circle: something needs attention.
    Alert,
    /// An eye: show what is hidden.
    Eye,
    /// An eye with a slash: hide it again.
    EyeOff,
    /// A person: the account.
    User,
    /// A key.
    Key,
    /// An arrow to the left.
    ArrowLeft,
    /// A slider: the viewing settings.
    Sliders,
    /// A monitor with a play mark: watch this device.
    Play,
    Keyboard,
    Shortcuts,
    Mouse,
    Collapse,
    Expand,
}

/// Paint `icon` centred in `rect`, scaled to the box's smaller side.
pub fn paint_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    // The desktop icons are drawn in a 22 px box.
    let k = rect.width().min(rect.height()) / 22.0;
    let q = |x: f32, y: f32| c + vec2(x, y) * k;
    let s = Stroke::new(ICON_STROKE, color);
    match icon {
        Icon::Monitor => {
            p.rect_stroke(
                Rect::from_center_size(q(0.0, -2.0), vec2(20.0, 14.0) * k),
                2.0 * k,
                s,
                StrokeKind::Inside,
            );
            p.line_segment([q(0.0, 5.0), q(0.0, 9.0)], s);
            p.line_segment([q(-5.0, 9.0), q(5.0, 9.0)], s);
        }
        Icon::Refresh => {
            let points = (0..=32)
                .map(|i| {
                    let angle = std::f32::consts::FRAC_PI_4
                        + i as f32 / 32.0 * (std::f32::consts::TAU - std::f32::consts::FRAC_PI_4);
                    q(-2.0, 0.0) + vec2(angle.cos(), angle.sin()) * 8.0 * k
                })
                .collect();
            p.add(Shape::line(points, s));
            p.add(Shape::line(
                vec![q(2.0, -4.0), q(6.0, 0.0), q(10.0, -4.0)],
                s,
            ));
        }
        Icon::Logout => {
            p.add(Shape::line(
                vec![q(-1.0, -8.0), q(-8.0, -8.0), q(-8.0, 8.0), q(-1.0, 8.0)],
                s,
            ));
            p.line_segment([q(-2.0, 0.0), q(9.0, 0.0)], s);
            p.add(Shape::line(vec![q(5.0, -4.0), q(9.0, 0.0), q(5.0, 4.0)], s));
        }
        Icon::Server => {
            for y in [-5.5, 0.5, 6.5] {
                p.rect_stroke(
                    Rect::from_center_size(q(0.0, y), vec2(18.0, 5.0) * k),
                    1.5 * k,
                    s,
                    StrokeKind::Inside,
                );
            }
        }
        Icon::Alert => {
            p.circle_stroke(c, 8.5 * k, s);
            p.line_segment([q(0.0, -4.5), q(0.0, 1.5)], s);
            p.circle_filled(q(0.0, 4.8), 1.1 * k, color);
        }
        Icon::Eye | Icon::EyeOff => {
            let points = [
                (-9.0, 0.0),
                (-5.0, -5.0),
                (0.0, -6.0),
                (5.0, -5.0),
                (9.0, 0.0),
                (5.0, 5.0),
                (0.0, 6.0),
                (-5.0, 5.0),
            ]
            .map(|(x, y)| q(x, y))
            .to_vec();
            p.add(Shape::closed_line(points, s));
            p.circle_stroke(c, 2.5 * k, s);
            if icon == Icon::EyeOff {
                p.line_segment([q(-8.0, 8.0), q(8.0, -8.0)], s);
            }
        }
        Icon::User => {
            p.circle_stroke(q(0.0, -4.0), 4.0 * k, s);
            p.add(Shape::line(
                vec![
                    q(-8.0, 8.5),
                    q(-6.0, 3.0),
                    q(0.0, 1.5),
                    q(6.0, 3.0),
                    q(8.0, 8.5),
                ],
                s,
            ));
        }
        Icon::Key => {
            p.circle_stroke(q(-5.0, 0.0), 4.0 * k, s);
            p.line_segment([q(-1.0, 0.0), q(9.0, 0.0)], s);
            p.line_segment([q(5.0, 0.0), q(5.0, 4.0)], s);
            p.line_segment([q(8.5, 0.0), q(8.5, 3.5)], s);
        }
        Icon::ArrowLeft => {
            p.line_segment([q(8.0, 0.0), q(-8.0, 0.0)], s);
            p.add(Shape::line(
                vec![q(-3.0, -5.0), q(-8.0, 0.0), q(-3.0, 5.0)],
                s,
            ));
        }
        Icon::Sliders => {
            for y in [-6.0, 0.0, 6.0] {
                p.line_segment([q(-9.0, y), q(9.0, y)], s);
            }
            p.circle_filled(q(-3.0, -6.0), 2.2 * k, color);
            p.circle_filled(q(4.0, 0.0), 2.2 * k, color);
            p.circle_filled(q(-5.0, 6.0), 2.2 * k, color);
        }
        Icon::Play => {
            p.add(Shape::closed_line(
                vec![q(-4.0, -6.0), q(6.0, 0.0), q(-4.0, 6.0)],
                s,
            ));
        }
        Icon::Keyboard => {
            p.rect_stroke(
                rect.shrink2(vec2(0.5, 3.5) * k),
                2.5 * k,
                s,
                StrokeKind::Inside,
            );
            for y in [-3.0, 0.0] {
                for x in [-6.0, -2.0, 2.0, 6.0] {
                    p.circle_filled(q(x, y), k, color);
                }
            }
            p.line_segment([q(-4.0, 3.5), q(4.0, 3.5)], s);
        }
        Icon::Shortcuts => {
            for x in [-1.0, 1.0] {
                for y in [-1.0, 1.0] {
                    p.circle_stroke(q(6.0 * x, 6.0 * y), 3.0 * k, s);
                }
                p.line_segment([q(3.0 * x, -6.0), q(3.0 * x, 6.0)], s);
                p.line_segment([q(-6.0, 3.0 * x), q(6.0, 3.0 * x)], s);
            }
        }
        Icon::Mouse => {
            p.rect_stroke(
                rect.shrink2(vec2(4.0, 1.0) * k),
                7.0 * k,
                s,
                StrokeKind::Inside,
            );
            p.line_segment([q(0.0, -5.0), q(0.0, -1.5)], s);
        }
        Icon::Collapse | Icon::Expand => {
            let x = if icon == Icon::Collapse { 3.0 } else { -3.0 };
            p.add(Shape::line(vec![q(-x, -6.0), q(x, 0.0), q(-x, 6.0)], s));
        }
    }
}

/// The device's system mark, as the desktop's device lists show it.
pub fn system_icon(p: &Painter, rect: Rect, platform: &str) {
    let r = rect.shrink(rect.width() * 0.12);
    match platform {
        "Windows" => {
            let side = (r.width() - r.width() * 0.1) / 2.0;
            for y in 0..2 {
                for x in 0..2 {
                    p.rect_filled(
                        Rect::from_min_size(
                            r.min
                                + vec2(
                                    x as f32 * (side + r.width() * 0.1),
                                    y as f32 * (side + r.width() * 0.1),
                                ),
                            vec2(side, side),
                        ),
                        1.0,
                        Color32::from_rgb(84, 163, 255),
                    );
                }
            }
        }
        "macOS" => {
            p.rect_filled(r, 4.0, Color32::from_rgb(109, 180, 245));
            p.rect_filled(
                Rect::from_min_max(r.center_top(), r.max),
                3.0,
                Color32::from_rgb(223, 237, 250),
            );
            for x in [0.28, 0.72] {
                p.line_segment(
                    [
                        r.min + vec2(r.width() * x, r.height() * 0.3),
                        r.min + vec2(r.width() * x, r.height() * 0.43),
                    ],
                    Stroke::new(1.4, pal().bg),
                );
            }
            p.add(Shape::line(
                vec![
                    r.min + vec2(r.width() * 0.25, r.height() * 0.67),
                    r.min + vec2(r.width() * 0.5, r.height() * 0.75),
                    r.min + vec2(r.width() * 0.76, r.height() * 0.66),
                ],
                Stroke::new(1.4, pal().bg),
            ));
        }
        "Android" => {
            let green = Color32::from_rgb(118, 214, 160);
            let head = Rect::from_min_max(
                r.min + vec2(0.0, r.height() * 0.2),
                r.max - vec2(0.0, r.height() * 0.12),
            );
            p.rect_filled(
                head,
                egui::CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 3,
                    se: 3,
                },
                green,
            );
            for x in [0.3, 0.7] {
                p.circle_filled(
                    r.min + vec2(r.width() * x, r.height() * 0.48),
                    r.width() * 0.045,
                    pal().bg,
                );
                p.line_segment(
                    [
                        r.min + vec2(r.width() * x, r.height() * 0.24),
                        r.min + vec2(r.width() * (if x < 0.5 { 0.15 } else { 0.85 }), 0.0),
                    ],
                    Stroke::new(1.5, green),
                );
            }
        }
        "iOS" => {
            p.rect_filled(r, 5.0, Color32::from_rgb(226, 230, 244));
            p.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "iOS",
                egui::FontId::proportional(r.width() * 0.35),
                pal().bg,
            );
        }
        "Web" => {
            // A globe: a browser login.
            let blue = Color32::from_rgb(84, 163, 255);
            let stroke = Stroke::new((r.width() * 0.08).max(1.2), blue);
            let c = r.center();
            let radius = r.width() * 0.46;
            p.circle_stroke(c, radius, stroke);
            p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], stroke);
            let meridian = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * (i as f32 / 16.0 - 0.5);
                    c + vec2(a.cos() * radius * 0.45, a.sin() * radius)
                })
                .collect::<Vec<_>>();
            p.add(Shape::line(meridian.clone(), stroke));
            p.add(Shape::line(
                meridian
                    .iter()
                    .map(|q| pos2(2.0 * c.x - q.x, q.y))
                    .collect(),
                stroke,
            ));
        }
        _ => paint_icon(p, r, Icon::Monitor, pal().muted),
    }
}
