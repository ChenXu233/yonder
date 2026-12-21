//! Non-interactive viewer overlay with a text column and a stereo output meter.
use crate::theme;
use std::time::Duration;

const COMPACT_HUD_WIDTH: f32 = 140.0;
const COMPACT_METER_WIDTH: f32 = 37.0;
const COMPACT_COLUMN_GAP: f32 = 8.0;

/// Give the post-volume left and right output levels as linear amplitudes.
/// Muting also clears the held peaks immediately.
pub fn compact(
    ctx: &egui::Context,
    title: &str,
    levels: [f32; 2],
    muted: bool,
    add_lines: impl FnOnce(&mut egui::Ui),
) {
    egui::Window::new(title)
        .id(egui::Id::new("performance-compact"))
        // This HUD has no controls. In particular, it must not become the
        // foreground layer used by the raw-mouse and annotation hit tests.
        .interactable(false)
        .anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -44.0])
        .min_width(COMPACT_HUD_WIDTH)
        .max_width(COMPACT_HUD_WIDTH)
        .resizable(false)
        .collapsible(false)
        .title_bar(false)
        .frame(compact_performance_frame())
        .show(ctx, |ui| {
            ui.visuals_mut().override_text_color = Some(egui::Color32::WHITE);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.set_width(COMPACT_HUD_WIDTH);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = COMPACT_COLUMN_GAP;
                let text = ui.vertical(|ui| {
                    // Keep both columns stationary when a value gains digits.
                    ui.set_width(COMPACT_HUD_WIDTH - COMPACT_METER_WIDTH - COMPACT_COLUMN_GAP);
                    add_lines(ui);
                });
                compact_audio_meter(ui, levels, muted, text.response.rect.height());
            });
        });
}

fn compact_audio_meter(ui: &mut egui::Ui, levels: [f32; 2], muted: bool, height: f32) {
    let now = ui.input(|input| input.time);
    let peak_id = ui.id().with("stereo-meter-peaks");
    let (fill, peaks) = ui.ctx().data_mut(|data| {
        let mut peaks = data
            .get_temp::<[(f32, f64); 2]>(peak_id)
            .unwrap_or_default();
        let fill = update_meter(levels, muted, now, &mut peaks);
        data.insert_temp(peak_id, peaks);
        (fill, peaks)
    });
    // The meter moves only with sound or a falling peak; the figures beside
    // it follow the overlay's slower refresh.
    if fill
        .iter()
        .chain(peaks.iter().map(|(level, _)| level))
        .any(|level| *level > 0.0)
    {
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(COMPACT_METER_WIDTH, height),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    let ink = theme::MUTED;
    let font = egui::FontId::monospace(7.5);
    let top = rect.top() + 12.0;
    let bottom = rect.bottom() - 4.0;
    let meter_height = bottom - top;
    let y_at = |level: f32| bottom - meter_height * level;
    for (channel, name) in ["L", "R"].into_iter().enumerate() {
        let left = rect.left() + channel as f32 * 8.0;
        painter.text(
            egui::pos2(left + 2.5, rect.top()),
            egui::Align2::CENTER_TOP,
            name,
            font.clone(),
            ink,
        );
        for segment in 0..24 {
            let color = if fill[channel] * 24.0 > segment as f32 {
                match segment {
                    22.. => theme::RED,
                    17..=21 => theme::AMBER,
                    _ => theme::GREEN,
                }
            } else {
                egui::Color32::from_white_alpha(24)
            };
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(left, y_at((segment + 1) as f32 / 24.0)),
                    egui::vec2(5.0, (meter_height / 24.0 - 1.0).max(1.0)),
                ),
                0.5,
                color,
            );
        }
        if peaks[channel].0 > 0.0 {
            let y = y_at(peaks[channel].0);
            painter.line_segment(
                [egui::pos2(left, y), egui::pos2(left + 5.0, y)],
                egui::Stroke::new(1.0, theme::TEXT),
            );
        }
    }
    painter.text(
        egui::pos2(rect.right(), rect.top()),
        egui::Align2::RIGHT_TOP,
        "dB",
        font.clone(),
        ink,
    );
    for db in [0, -6, -12, -24, -36, -48, -60] {
        let y = y_at((db as f32 + 60.0) / 60.0);
        painter.line_segment(
            [
                egui::pos2(rect.left() + 16.0, y),
                egui::pos2(rect.left() + 18.0, y),
            ],
            egui::Stroke::new(1.0, theme::DISABLED),
        );
        painter.text(
            egui::pos2(rect.right(), y),
            egui::Align2::RIGHT_CENTER,
            db.to_string(),
            font.clone(),
            ink,
        );
    }
}

fn update_meter(levels: [f32; 2], muted: bool, now: f64, peaks: &mut [(f32, f64); 2]) -> [f32; 2] {
    let fill = levels.map(|level| {
        if level > 0.0 {
            ((20.0 * level.log10() + 60.0) / 60.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    for channel in 0..2 {
        if muted {
            peaks[channel] = (0.0, now);
        } else if fill[channel] >= peaks[channel].0 || now >= peaks[channel].1 {
            peaks[channel] = (fill[channel], now + 0.8);
        }
    }
    fill
}

fn compact_performance_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(egui::Color32::from_black_alpha(165))
        .stroke(egui::Stroke::NONE)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(7, 5))
}

pub fn line(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .monospace()
                .size(theme::MICRO)
                .color(color.gamma_multiply(0.78)),
        )
        .truncate(),
    );
}

#[cfg(test)]
mod tests {
    use super::update_meter;

    #[test]
    fn linear_amplitudes_fill_the_minus_sixty_to_zero_db_range() {
        let mut peaks = [(0.0, 0.0); 2];
        assert_eq!(
            update_meter([0.0001, 1.5], false, 0.0, &mut peaks),
            [0.0, 1.0]
        );
        let fill = update_meter([0.1, 0.01], false, 1.0, &mut peaks);
        assert!((fill[0] - 2.0 / 3.0).abs() < 0.00001);
        assert!((fill[1] - 1.0 / 3.0).abs() < 0.00001);
    }

    #[test]
    fn channels_hold_peaks_independently_until_expired_or_muted() {
        let mut peaks = [(0.0, 0.0); 2];
        update_meter([1.0, 0.0], false, 0.0, &mut peaks);
        update_meter([0.0, 1.0], false, 0.6, &mut peaks);
        assert_eq!(peaks.map(|p| p.0), [1.0, 1.0]);
        update_meter([0.0, 0.0], false, 0.8, &mut peaks);
        assert_eq!(peaks.map(|p| p.0), [0.0, 1.0]);
        update_meter([0.0, 0.0], true, 1.0, &mut peaks);
        assert_eq!(peaks.map(|p| p.0), [0.0, 0.0]);
    }
}
