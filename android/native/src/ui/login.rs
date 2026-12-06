//! The sign-in card: the brand on top, the form below. It follows the
//! desktop's `src/ui/login.rs` and `login_page`: one card on the page
//! background, a logo, a step title, labelled fields and one primary action.

use egui::{Align, Color32, RichText, Sense, Stroke, StrokeKind, vec2};

use super::branding;
use super::controls::{self, field, password_field};
use super::icons::{Icon, paint_icon};
use super::theme::{
    self, ACCENT, BG, CONTROL_HEIGHT, LINE, LOGIN_CARD_MARGIN, LOGIN_CARD_WIDTH, LOGIN_HEADER,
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

/// The card with the logo on top; `content` draws the current step. The card
/// is as tall as its content, so a status line does not leave a hole.
pub fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let bounds = ui.available_rect_before_wrap();
    let width = LOGIN_CARD_WIDTH.min(bounds.width() - 2.0 * PAGE_GUTTER);
    let card = egui::Rect::from_min_size(
        egui::pos2(bounds.center().x - width / 2.0, bounds.top() + PAGE_GUTTER),
        vec2(width, bounds.height() - 2.0 * PAGE_GUTTER),
    );

    // The form scrolls inside the card when the keyboard leaves little room.
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("sign-in")
            .max_rect(card.shrink2(vec2(LOGIN_CARD_MARGIN, 0.0)))
            .layout(egui::Layout::top_down(Align::Min)),
    );
    body.spacing_mut().item_spacing.y = 8.0;
    let header = LOGIN_HEADER.min(body.available_height() * 0.4);
    let logo = branding::logo_size(LOGO_HEIGHT);
    branding::paint_logo(
        body.painter(),
        card.center().x - logo.x * 0.5,
        card.top() + header * 0.5 + 8.0,
        LOGO_HEIGHT,
        TEXT,
    );
    body.add_space(header.max(LOGO_HEIGHT + 24.0) - LOGO_HEIGHT - 16.0);

    egui::ScrollArea::vertical()
        .id_salt("sign-in-scroll")
        .auto_shrink([false, false])
        .show(&mut body, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            content(ui);
        });
}

/// The card's background and border, painted behind the form. Called before
/// [`card`] so the fields draw on top of it.
pub fn card_backdrop(ui: &mut egui::Ui) -> egui::Rect {
    let bounds = ui.available_rect_before_wrap();
    let width = LOGIN_CARD_WIDTH.min(bounds.width() - 2.0 * PAGE_GUTTER);
    let rect = egui::Rect::from_min_size(
        egui::pos2(bounds.center().x - width / 2.0, bounds.top() + PAGE_GUTTER),
        vec2(width, bounds.height() - 2.0 * PAGE_GUTTER),
    );
    let painter = ui.painter();
    painter.rect_filled(
        rect.translate(vec2(0.0, 10.0)),
        PANEL_RADIUS,
        Color32::from_black_alpha(36),
    );
    painter.rect_filled(rect, PANEL_RADIUS, SURFACE);
    painter.rect_stroke(
        rect,
        PANEL_RADIUS,
        Stroke::new(1.0, LINE),
        StrokeKind::Inside,
    );
    rect
}

const PAGE_GUTTER: f32 = 16.0;

fn step_title(ui: &mut egui::Ui, title: &str, detail: &str) {
    ui.label(RichText::new(title).size(theme::DIALOG_TITLE).strong());
    if !detail.is_empty() {
        ui.add(egui::Label::new(RichText::new(detail).size(SMALL).color(MUTED)).wrap());
    }
    ui.add_space(6.0);
}

/// A labelled field with an icon in front of its label.
fn field_label(ui: &mut egui::Ui, icon: Icon, label: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        paint_icon(ui.painter(), rect, icon, MUTED);
        ui.label(RichText::new(label).size(SMALL).color(MUTED));
    });
}

/// The sign-in form: server, account and password, then the primary action.
/// `busy` shows a spinner on the button; `error` is the last failure.
pub fn form(
    ui: &mut egui::Ui,
    form: &mut LoginForm,
    busy: bool,
    error: &str,
) -> LoginAction {
    let mut action = LoginAction::default();
    let width = ui.available_width();
    let enabled = !busy;

    step_title(ui, "登录 Farwing", "使用自建服务器上的账号连接你的设备。");

    ui.add_enabled_ui(enabled, |ui| {
        field_label(ui, Icon::Server, "服务器地址");
        ui.add_sized(
            [width, CONTROL_HEIGHT],
            field(&mut form.server, "farwing.example.com:8443"),
        );
        ui.add_space(4.0);
        field_label(ui, Icon::User, "用户名");
        let response = ui.add_sized(
            [width, CONTROL_HEIGHT],
            field(&mut form.username, "用户名"),
        );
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
                egui::Button::new("").fill(SURFACE).stroke(Stroke::new(1.0, LINE)),
            );
            let color = if toggle.hovered() { TEXT } else { MUTED };
            paint_icon(
                ui.painter(),
                egui::Rect::from_center_size(toggle.rect.center(), vec2(22.0, 22.0)),
                if form.show_password {
                    Icon::EyeOff
                } else {
                    Icon::Eye
                },
                color,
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
    let ready = enabled && form.can_submit();
    if controls::submit_row(ui, "登录", busy, ready).clicked() {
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

/// The accent-colored focus ring around the field being edited.
pub fn focus_ring(ui: &mut egui::Ui, rect: egui::Rect) {
    ui.painter().rect_stroke(
        rect.expand(1.0),
        theme::CONTROL_RADIUS,
        Stroke::new(1.5, ACCENT),
        StrokeKind::Outside,
    );
}
