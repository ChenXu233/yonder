//! The sign-in card: the brand on top, the form below. It follows the
//! desktop's `src/ui/login.rs` and `login_page`: one card on the page
//! background, the logo, a step title, labelled fields and one primary action.
//! The copy matches the desktop client's Chinese strings.

use egui::{Align, Color32, Rect, RichText, Sense, Stroke, StrokeKind, vec2};

use super::branding;
use super::controls::{self, field, password_field};
use super::icons::{Icon, paint_icon};
use super::theme::{
    self, ACCENT, CONTROL_HEIGHT, CONTROL_RADIUS, LINE, LOGIN_CARD_MARGIN, LOGIN_CARD_WIDTH,
    LOGO_HEIGHT, MUTED, PANEL_RADIUS, RED, SMALL, SURFACE, TEXT,
};

/// What the sign-in form asks for.
#[derive(Default)]
pub struct LoginForm {
    pub server: String,
    pub username: String,
    pub password: String,
    /// Show the password in clear text.
    pub show_password: bool,
}

impl LoginForm {
    pub fn can_submit(&self) -> bool {
        !self.server.trim().is_empty()
            && !self.username.trim().is_empty()
            && !self.password.is_empty()
    }
}

/// What the card's buttons asked for.
#[derive(Default)]
pub struct LoginAction {
    pub submit: bool,
}

/// The space between the screen edge and the card.
const PAGE_GUTTER: f32 = 16.0;
/// The logo's band at the top of the card.
const LOGO_BAND: f32 = 76.0;
/// The space above the first step title.
const TITLE_GAP: f32 = 26.0;
/// The id under which the measured content height is remembered.
fn measured_id() -> egui::Id {
    egui::Id::new("sign-in-content-height")
}

/// Where the card goes: as wide as the desktop's column, as tall as its
/// content, vertically centred when the screen has room to spare.
fn card_rect(ui: &egui::Ui, content_height: Option<f32>) -> Rect {
    let bounds = ui.available_rect_before_wrap();
    let width = LOGIN_CARD_WIDTH.min(bounds.width() - 2.0 * PAGE_GUTTER);
    let height = content_height
        .map(|height| LOGO_BAND + TITLE_GAP + height + LOGIN_CARD_MARGIN)
        .unwrap_or_else(|| (bounds.height() - 2.0 * PAGE_GUTTER).min(620.0));
    let height = height.min(bounds.height() - 2.0 * PAGE_GUTTER);
    let top = bounds.top() + ((bounds.height() - height) / 2.0).max(PAGE_GUTTER);
    Rect::from_min_size(
        egui::pos2(bounds.center().x - width / 2.0, top),
        vec2(width, height),
    )
}

/// The sign-in card with the logo on top; `content` draws the form. The card
/// is as tall as its content, measured on the previous frame, so a status line
/// does not leave a hole and a short form does not fill the screen.
pub fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let measured = ui.ctx().data(|data| data.get_temp::<f32>(measured_id()));
    let card = card_rect(ui, measured);

    let painter = ui.painter();
    painter.rect_filled(
        card.translate(vec2(0.0, 10.0)),
        PANEL_RADIUS,
        Color32::from_black_alpha(36),
    );
    painter.rect_filled(card, PANEL_RADIUS, SURFACE);
    painter.rect_stroke(
        card,
        PANEL_RADIUS,
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );

    let logo = branding::logo_size(LOGO_HEIGHT);
    branding::paint_logo(
        painter,
        card.center().x - logo.x * 0.5,
        card.top() + LOGO_BAND * 0.5,
        LOGO_HEIGHT,
        TEXT,
    );

    let column = Rect::from_min_max(
        egui::pos2(card.left() + LOGIN_CARD_MARGIN, card.top() + LOGO_BAND + TITLE_GAP),
        egui::pos2(card.right() - LOGIN_CARD_MARGIN, card.bottom() - LOGIN_CARD_MARGIN),
    );
    let used = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt("sign-in")
                .max_rect(column)
                .layout(egui::Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                // A short screen (the keyboard is up) scrolls instead of clipping.
                egui::ScrollArea::vertical()
                    .id_salt("sign-in-scroll")
                    .auto_shrink([false, false])
                    .show(ui, content)
                    .content_size
                    .y
            },
        )
        .inner;
    if measured.is_none_or(|height| (height - used).abs() > 0.5) {
        ui.ctx().data_mut(|data| data.insert_temp(measured_id(), used));
        ui.ctx().request_repaint();
    }
}

fn step_title(ui: &mut egui::Ui, title: &str, detail: &str) {
    ui.label(RichText::new(title).size(theme::DIALOG_TITLE).strong());
    if !detail.is_empty() {
        ui.add(egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).wrap());
    }
    ui.add_space(6.0);
}

/// A field's label with a small icon in front of it.
fn field_label(ui: &mut egui::Ui, icon: Icon, label: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        paint_icon(ui.painter(), rect, icon, MUTED);
        ui.label(RichText::new(label).size(SMALL).color(MUTED));
    });
}

/// The sign-in form: server, account and password, then the primary action.
/// `busy` shows a spinner on the button; `error` is the last failure.
pub fn form(ui: &mut egui::Ui, form: &mut LoginForm, busy: bool, error: &str) -> LoginAction {
    let mut action = LoginAction::default();
    let width = ui.available_width();

    step_title(ui, "登录账号", "使用自建服务器上的账号连接你的设备。");

    ui.add_enabled_ui(!busy, |ui| {
        field_label(ui, Icon::Server, "服务器地址");
        ui.add_sized(
            [width, CONTROL_HEIGHT],
            field(&mut form.server, "例如 farwing.example.com:8443"),
        );
        ui.add_space(4.0);
        field_label(ui, Icon::User, "用户名");
        ui.add_sized([width, CONTROL_HEIGHT], field(&mut form.username, "用户名"));
        ui.add_space(4.0);
        field_label(ui, Icon::Key, "密码");
        ui.horizontal(|ui| {
            let field_width = width - CONTROL_HEIGHT - ui.spacing().item_spacing.x;
            let response = ui.add_sized(
                [field_width, CONTROL_HEIGHT],
                password_field(&mut form.password, "密码"),
            );
            let toggle = ui.add_sized(
                [CONTROL_HEIGHT, CONTROL_HEIGHT],
                egui::Button::new("")
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(CONTROL_RADIUS),
            );
            paint_icon(
                ui.painter(),
                Rect::from_center_size(toggle.rect.center(), vec2(22.0, 22.0)),
                if form.show_password {
                    Icon::EyeOff
                } else {
                    Icon::Eye
                },
                if toggle.hovered() { TEXT } else { MUTED },
            );
            if toggle.clicked() {
                form.show_password = !form.show_password;
            }
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                action.submit = form.can_submit();
            }
        });
    });

    ui.add_space(6.0);
    if !error.is_empty() {
        controls::banner(ui, Icon::Alert, error, RED);
        ui.add_space(2.0);
    }
    if controls::submit_row(ui, "登录", busy, form.can_submit()).clicked() {
        action.submit = true;
    }
    ui.add_space(2.0);
    ui.add(
        egui::Label::new(
            RichText::new("服务器地址只接受 HTTPS；自签名证书需在服务器端信任。")
                .size(SMALL)
                .color(MUTED),
        )
        .wrap(),
    );
    action
}

/// The accent focus ring around the field being edited.
pub fn focus_ring(ui: &mut egui::Ui, rect: Rect) {
    ui.painter().rect_stroke(
        rect.expand(1.0),
        CONTROL_RADIUS,
        Stroke::new(1.5, ACCENT),
        StrokeKind::Outside,
    );
}
