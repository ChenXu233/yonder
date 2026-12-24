//! The sign-in card: the brand on top, the form below. Fixed-height supporting
//! slots and fixed action rows mean validation errors and busy spinners never
//! push the login button. Pure egui/std + `crate::login_strings` so
//! `tools/ui-preview` can render the exact same form.

use crate::ui::theme::pal;
use egui::{Align, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, vec2};

use super::branding;
use super::controls;
use super::icons::paint_icon;
use super::theme::{self, LOGIN_CARD_MARGIN, LOGIN_CARD_WIDTH, LOGO_HEIGHT, PANEL_RADIUS, SMALL};
use crate::login_strings::{UiLang, text_for};

pub const CHANGED_SERVER: u8 = 1;
pub const CHANGED_USERNAME: u8 = 2;
pub const CHANGED_PASSWORD: u8 = 4;

const FIELD_HEIGHT: f32 = 48.0;
const LABEL_HEIGHT: f32 = 24.0;
const SUPPORTING_HEIGHT: f32 = 36.0;
const ACTION_HEIGHT: f32 = 48.0;

pub fn server_field_id() -> egui::Id {
    egui::Id::new("yonder-login-server")
}

pub fn username_field_id() -> egui::Id {
    egui::Id::new("yonder-login-username")
}

pub fn password_field_id() -> egui::Id {
    egui::Id::new("yonder-login-password")
}

/// Button requests queued for `ControllerApp` to execute at the end of the
/// same frame (works without `pages.rs` knowing new button types).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoginRequests {
    pub cancel: bool,
    pub retry_restore: bool,
    pub use_password: bool,
    pub open_cert: bool,
}

/// What the sign-in form asks for and reports back.
#[derive(Default)]
pub struct LoginForm {
    pub server: String,
    pub username: String,
    pub password: String,
    /// Show the password in clear text.
    pub show_password: bool,
    pub server_error: String,
    pub username_error: String,
    pub password_error: String,
    /// Non-blocking informational notice (cancelled, pin saved, etc.).
    pub notice: String,
    /// Persistent secure-storage fallback warning.
    pub security_warning: String,
    /// Normalized origin hint for the server supporting line.
    pub server_origin_hint: String,
    /// Stage text drawn beside the busy spinner (e.g. "正在验证账号…").
    pub stage_text: String,
    /// `Restored::Unreachable` with a saved token: show passwordless retry row.
    pub offline_restore: bool,
    /// Synced by `ControllerApp` from `i18n::language()`.
    pub language_en: bool,
    /// Synced from `preferences.secure_keyboard_compat`: password `inputType`
    /// uses plain text (no OEM secure keyboard hijack) while local mask stays on.
    pub secure_keyboard_compat: bool,
    pub requests: LoginRequests,
    pub changed_mask: u8,
}

impl LoginForm {
    pub fn can_submit(&self) -> bool {
        !self.server.trim().is_empty()
            && !self.username.trim().is_empty()
            && !self.password.is_empty()
            && self.password.len() <= 1024
    }

    pub fn lang(&self) -> UiLang {
        UiLang::from_en_flag(self.language_en)
    }
}

/// What the card's buttons asked for (`pages.rs` consumes `submit`; the other
/// buttons are queued in `LoginForm::requests`).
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

fn card_rect(ui: &egui::Ui, content_height: Option<f32>) -> Rect {
    let bounds = ui.available_rect_before_wrap();
    let width = LOGIN_CARD_WIDTH.min(bounds.width() - 2.0 * PAGE_GUTTER);
    let height = content_height
        .map(|height| LOGO_BAND + TITLE_GAP + height + LOGIN_CARD_MARGIN)
        .unwrap_or_else(|| (bounds.height() - 2.0 * PAGE_GUTTER).min(660.0));
    let height = height.min(bounds.height() - 2.0 * PAGE_GUTTER);
    let top = bounds.top() + ((bounds.height() - height) / 2.0).max(PAGE_GUTTER);
    Rect::from_min_size(
        egui::pos2(bounds.center().x - width / 2.0, top),
        vec2(width, height),
    )
}

/// The sign-in card with the logo on top; `content` draws the form.
pub fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let measured = ui.ctx().data(|data| data.get_temp::<f32>(measured_id()));
    let card = card_rect(ui, measured);

    let painter = ui.painter();
    painter.rect_filled(
        card.translate(vec2(0.0, 10.0)),
        PANEL_RADIUS,
        Color32::from_black_alpha(36),
    );
    painter.rect_filled(card, PANEL_RADIUS, pal().surface);
    painter.rect_stroke(
        card,
        PANEL_RADIUS,
        Stroke::new(1.0, pal().line),
        StrokeKind::Inside,
    );

    let logo = branding::logo_size(LOGO_HEIGHT);
    branding::paint_logo(
        painter,
        card.center().x - logo.x * 0.5,
        card.top() + LOGO_BAND * 0.5,
        LOGO_HEIGHT,
        pal().text,
    );
    painter.text(
        egui::pos2(card.center().x, card.top() + LOGO_BAND),
        egui::Align2::CENTER_CENTER,
        crate::i18n::settings::settings_t(crate::i18n::lang()).brand_slogan,
        FontId::proportional(SMALL),
        pal().muted,
    );

    let column = Rect::from_min_max(
        egui::pos2(
            card.left() + LOGIN_CARD_MARGIN,
            card.top() + LOGO_BAND + TITLE_GAP,
        ),
        egui::pos2(
            card.right() - LOGIN_CARD_MARGIN,
            card.bottom() - LOGIN_CARD_MARGIN,
        ),
    );
    let used = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt("sign-in")
                .max_rect(column)
                .layout(egui::Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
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
        ui.ctx()
            .data_mut(|data| data.insert_temp(measured_id(), used));
        ui.ctx().request_repaint();
    }
}

fn step_title(ui: &mut egui::Ui, title: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(theme::DIALOG_TITLE),
        pal().text,
    );
}

/// A field's label with a small icon in front of it at a fixed height (never
/// inflated by the theme's 46px interact size).
fn field_label(ui: &mut egui::Ui, icon: super::icons::Icon, label: &str) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), LABEL_HEIGHT), Sense::hover());
    let painter = ui.painter();
    paint_icon(
        &painter,
        Rect::from_center_size(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            vec2(16.0, 16.0),
        ),
        icon,
        pal().muted,
    );
    painter.text(
        egui::pos2(rect.left() + 20.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(SMALL),
        pal().muted,
    );
}

/// Draws supporting or error text inside a pre-allocated fixed slot. The slot
/// height never changes and painting is clipped to `rect`.
fn draw_support_slot(ui: &mut egui::Ui, text: &str, error: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, SUPPORTING_HEIGHT), Sense::hover());
    if !text.is_empty() && ui.is_rect_visible(rect) {
        let color = if error { pal().red } else { pal().muted };
        let painter = ui.painter().with_clip_rect(rect);
        let x = if error {
            paint_icon(
                &painter,
                Rect::from_center_size(
                    egui::pos2(rect.left() + 7.0, rect.center().y),
                    vec2(14.0, 14.0),
                ),
                super::icons::Icon::Alert,
                color,
            );
            rect.left() + 18.0
        } else {
            rect.left() + 2.0
        };
        let galley = painter.layout(
            text.to_owned(),
            FontId::proportional(SMALL),
            color,
            (rect.right() - x).max(10.0),
        );
        painter.galley(Pos2::new(x, rect.top() + 2.0), galley, color);
    }
    if !text.is_empty() {
        response.on_hover_text(text.to_owned())
    } else {
        response
    }
}

/// The sign-in form. `busy` covers both sign-in and restore in-flight work;
/// `error` is `ControllerApp.login_error` drawn inside the fixed status slot.
pub fn form(ui: &mut egui::Ui, form: &mut LoginForm, busy: bool, error: &str) -> LoginAction {
    let old_item_spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;

    let mut action = LoginAction::default();
    let width = ui.available_width();
    let s = text_for(form.lang());

    step_title(ui, s.sign_in_title);

    // Server field stays editable/viewable while busy (not `enabled=false`).
    field_label(ui, super::icons::Icon::Server, s.server_label);
    let server_field = controls::native_field_slot(
        ui,
        crate::native_fields::KEY_LOGIN_SERVER,
        server_field_id(),
        vec2(width, FIELD_HEIGHT),
        crate::native_fields::NativeFieldKind::ServerUrl,
        s.server_hint,
        s.server_label,
        &mut form.server,
        false,
        false,
        true,
        false,
        false,
    );
    if server_field.changed() {
        form.server_error.clear();
        form.changed_mask |= CHANGED_SERVER;
    }
    if !form.server_error.is_empty() {
        draw_support_slot(ui, &form.server_error, true);
    } else if !form.server_origin_hint.is_empty() {
        draw_support_slot(ui, &form.server_origin_hint, false);
    } else {
        draw_support_slot(ui, s.server_support, false);
    }

    field_label(ui, super::icons::Icon::User, s.username_label);
    let user_field = controls::native_field_slot(
        ui,
        crate::native_fields::KEY_LOGIN_USERNAME,
        username_field_id(),
        vec2(width, FIELD_HEIGHT),
        crate::native_fields::NativeFieldKind::Username,
        s.username_hint,
        s.username_label,
        &mut form.username,
        false,
        false,
        true,
        false,
        false,
    );
    if user_field.changed() {
        form.username_error.clear();
        form.changed_mask |= CHANGED_USERNAME;
    }
    if !form.username_error.is_empty() {
        draw_support_slot(ui, &form.username_error, true);
    } else {
        draw_support_slot(ui, "", false);
    }

    field_label(ui, super::icons::Icon::Key, s.password_label);
    let pw_out = controls::password_row_sized(
        ui,
        &mut form.password,
        s.password_hint,
        &mut form.show_password,
        width,
        FIELD_HEIGHT,
        password_field_id(),
        form.language_en,
        form.secure_keyboard_compat,
    );
    if pw_out.changed {
        form.password_error.clear();
        form.changed_mask |= CHANGED_PASSWORD;
    }
    if pw_out.submitted {
        action.submit = form.can_submit();
    }
    if !form.password_error.is_empty() {
        draw_support_slot(ui, &form.password_error, true);
    } else {
        draw_support_slot(ui, s.password_support, false);
    }

    // Fixed global status slot: `login_error`, security fallback warning, or notice.
    if !error.is_empty() {
        draw_support_slot(ui, error, true);
    } else if !form.security_warning.is_empty() {
        draw_support_slot(ui, &form.security_warning, false);
    } else if !form.notice.is_empty() {
        draw_support_slot(ui, &form.notice, false);
    } else {
        draw_support_slot(ui, "", false);
    }

    ui.add_space(4.0);
    let stage_label = if !form.stage_text.is_empty() {
        form.stage_text.as_str()
    } else {
        s.stage_connecting
    };
    let button_label = if busy { stage_label } else { s.login_button };
    if controls::submit_row(ui, button_label, busy, form.can_submit()).clicked() {
        action.submit = true;
    }

    ui.add_space(8.0);
    // One fixed 48dp action row for all modes: cancel, offline restore pair, or
    // the certificate security entry. Never an extra banner pushing buttons.
    match (busy, form.offline_restore) {
        (true, _) => {
            if controls::sized_button(ui, s.cancel_button, vec2(width, ACTION_HEIGHT)).clicked() {
                form.requests.cancel = true;
            }
        }
        (false, true) => {
            ui.allocate_ui_with_layout(
                vec2(width, ACTION_HEIGHT),
                egui::Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    let half = ((width - 8.0) / 2.0).max(48.0);
                    if controls::sized_button(ui, s.retry_restore_button, vec2(half, ACTION_HEIGHT))
                        .clicked()
                    {
                        form.requests.retry_restore = true;
                    }
                    if controls::sized_button(ui, s.use_password_button, vec2(half, ACTION_HEIGHT))
                        .clicked()
                    {
                        form.requests.use_password = true;
                    }
                },
            );
        }
        (false, false) => {
            if controls::sized_button(ui, s.cert_entry_button, vec2(width, ACTION_HEIGHT)).clicked()
            {
                form.requests.open_cert = true;
            }
        }
    }

    ui.spacing_mut().item_spacing = old_item_spacing;
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::Shape;
    use egui::{Event, FullOutput, PointerButton};

    fn draw_frame(
        ctx: &egui::Context,
        model: &mut LoginForm,
        busy: bool,
        error: &str,
        time: f64,
        events: Vec<Event>,
    ) -> FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(411.0, 891.0))),
            focused: true,
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(controls::page_frame(ui.available_width()))
                .show(ui, |ui| {
                    form(ui, model, busy, error);
                });
        });
        out.textures_delta.clear();
        out
    }

    fn find_text<'a>(shape: &'a Shape, label: &str) -> Option<&'a egui::epaint::TextShape> {
        match shape {
            Shape::Text(t) if t.galley.text() == label => Some(t),
            Shape::Vec(v) => v.iter().find_map(|s| find_text(s, label)),
            _ => None,
        }
    }

    fn text_rect(out: &FullOutput, label: &str) -> Option<Rect> {
        let t = out.shapes.iter().find_map(|c| find_text(&c.shape, label))?;
        Some(Rect::from_min_size(t.pos, t.galley.size()))
    }

    fn smallest_rect_containing(shape: &Shape, point: Pos2, best: &mut Option<Rect>) {
        match shape {
            Shape::Rect(r) if r.rect.contains(point) => {
                let replace = match best {
                    Some(current) => r.rect.area() < current.area(),
                    None => true,
                };
                if replace {
                    *best = Some(r.rect);
                }
            }
            Shape::Vec(v) => {
                for child in v {
                    smallest_rect_containing(child, point, best);
                }
            }
            _ => {}
        }
    }

    fn button_rect(out: &FullOutput, label: &str) -> Rect {
        let text = text_rect(out, label).unwrap_or_else(|| panic!("missing text {label}"));
        let mut best = None;
        for c in &out.shapes {
            smallest_rect_containing(&c.shape, text.center(), &mut best);
        }
        best.unwrap_or_else(|| panic!("missing button rect for {label}"))
    }

    fn tap_events(pos: Pos2) -> [Vec<Event>; 2] {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        [
            vec![Event::PointerMoved(pos), button(true)],
            vec![button(false), Event::PointerGone],
        ]
    }

    fn valid_model() -> LoginForm {
        LoginForm {
            server: "yonder.example.com:8443".into(),
            username: "alice".into(),
            password: "pw".into(),
            ..Default::default()
        }
    }

    #[test]
    fn validation_errors_and_busy_stage_never_push_the_login_button() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let s = crate::login_strings::text_for(UiLang::Zh);

        let mut clean = valid_model();
        draw_frame(&ctx, &mut clean, false, "", 1.0, vec![]);
        let clean_out = draw_frame(&ctx, &mut clean, false, "", 2.0, vec![]);
        let clean_btn = button_rect(&clean_out, s.login_button);
        assert!(
            (clean_btn.height() - 48.0).abs() < 0.5,
            "submit height {clean_btn:?}"
        );

        let mut errors = valid_model();
        errors.server_error =
            "服务器地址无效：请填写 https:// 主机或主机:端口，不要含 http://".into();
        errors.username_error = "用户名不能为空且不能超过 128 字节".into();
        errors.password_error = "密码不能为空且不能超过 1024 字节".into();
        draw_frame(&ctx, &mut errors, false, "", 3.0, vec![]);
        let err_out = draw_frame(
            &ctx,
            &mut errors,
            false,
            "登录失败：服务器证书已变更，请重新核对指纹，一段很长的全局错误提示用来检验固定槽位",
            4.0,
            vec![],
        );
        let err_btn = button_rect(&err_out, s.login_button);
        assert_eq!(
            err_btn.top(),
            clean_btn.top(),
            "errors must not push login y"
        );
        assert_eq!(err_btn.bottom(), clean_btn.bottom());

        // Global status slot: long security warning or notice also never moves it.
        let mut warned = valid_model();
        warned.security_warning = s.keystore_fallback_warning.to_owned();
        draw_frame(&ctx, &mut warned, false, "", 5.0, vec![]);
        let warn_out = draw_frame(&ctx, &mut warned, false, "", 6.0, vec![]);
        assert_eq!(
            button_rect(&warn_out, s.login_button).top(),
            clean_btn.top()
        );

        // Busy slot draws real stage text and a fixed-height button at the same y.
        let mut busy = valid_model();
        busy.stage_text = s.stage_verifying.to_owned();
        draw_frame(&ctx, &mut busy, true, "", 7.0, vec![]);
        let busy_out = draw_frame(&ctx, &mut busy, true, "", 7.3, vec![]);
        assert!(
            text_rect(&busy_out, s.stage_verifying).is_some(),
            "busy button must show stage label text"
        );
        // Busy button rect located via its stage label inside the painted rect.
        let busy_btn = button_rect(&busy_out, s.stage_verifying);
        assert!((busy_btn.height() - 48.0).abs() < 0.5, "{busy_btn:?}");
        assert!((busy_btn.top() - clean_btn.top()).abs() < 0.01);

        // Bottom fixed slot: certificate entry, offline pair and cancel all sit
        // at the exact same top and >=48dp height.
        let bottom_plain = button_rect(&clean_out, s.cert_entry_button);
        assert!(bottom_plain.height() >= 48.0 - 0.01);

        let mut offline = valid_model();
        offline.offline_restore = true;
        draw_frame(&ctx, &mut offline, false, "", 8.0, vec![]);
        let off_out = draw_frame(&ctx, &mut offline, false, "", 9.0, vec![]);
        let retry = button_rect(&off_out, s.retry_restore_button);
        let use_pw = button_rect(&off_out, s.use_password_button);
        assert!(retry.height() >= 48.0 - 0.01 && use_pw.height() >= 48.0 - 0.01);
        assert!((retry.top() - bottom_plain.top()).abs() < 0.01);
        assert!((use_pw.top() - bottom_plain.top()).abs() < 0.01);
        assert_eq!(button_rect(&off_out, s.login_button).top(), clean_btn.top());
        assert!(retry.width() > 48.0 && use_pw.width() > 48.0);

        draw_frame(&ctx, &mut busy, true, "", 10.0, vec![]);
        let cancel_out = draw_frame(&ctx, &mut busy, true, "", 11.0, vec![]);
        let cancel_btn = button_rect(&cancel_out, s.cancel_button);
        assert!(cancel_btn.height() >= 48.0 - 0.01);
        assert!((cancel_btn.top() - bottom_plain.top()).abs() < 0.01);
    }

    #[test]
    fn editing_fields_during_and_after_busy_clears_errors_and_queues_requests() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        let s = crate::login_strings::text_for(UiLang::Zh);

        // Busy: native slots stay editable (simulated Java `change` text) and
        // cancel button queues cancel only.
        let mut busy = valid_model();
        busy.server_error = "old server error".into();
        busy.password_error = "old password error".into();
        crate::native_fields::begin_frame(&ctx);
        draw_frame(&ctx, &mut busy, true, "", 1.0, vec![]);
        crate::native_fields::simulate_native_change(
            &ctx,
            crate::native_fields::KEY_LOGIN_SERVER,
            "https://busy.example.com:9443",
        );
        draw_frame(&ctx, &mut busy, true, "", 1.2, vec![]);
        assert_eq!(
            busy.server, "https://busy.example.com:9443",
            "busy native server slot must stay editable"
        );
        assert!(
            busy.server_error.is_empty(),
            "edit clears server_error immediately"
        );
        assert_ne!(busy.changed_mask & CHANGED_SERVER, 0);
        assert!(
            !busy.password_error.is_empty(),
            "editing server keeps other field error"
        );
        assert!(!busy.requests.cancel, "typing never queues cancel");

        // Click cancel in busy mode: queues `requests.cancel`, never submit.
        draw_frame(&ctx, &mut busy, true, "", 2.0, vec![]);
        let out = draw_frame(&ctx, &mut busy, true, "", 2.1, vec![]);
        let cancel_pos = button_rect(&out, s.cancel_button).center();
        for ev in tap_events(cancel_pos) {
            draw_frame(&ctx, &mut busy, true, "", 2.2, ev);
        }
        assert!(busy.requests.cancel, "cancel tap must set requests.cancel");
        busy.requests.cancel = false;

        // Idle: native `change` updates username/password, clears their own
        // field errors and sets exact changed_mask bits.
        let mut idle = valid_model();
        idle.username_error = "user err".into();
        idle.password_error = "pw err".into();
        idle.changed_mask = 0;
        draw_frame(&ctx, &mut idle, false, "", 3.0, vec![]);
        crate::native_fields::simulate_native_change(
            &ctx,
            crate::native_fields::KEY_LOGIN_USERNAME,
            "alice2",
        );
        draw_frame(&ctx, &mut idle, false, "", 3.1, vec![]);
        assert_eq!(idle.username, "alice2");
        assert!(idle.username_error.is_empty());
        assert_ne!(idle.changed_mask & CHANGED_USERNAME, 0);
        assert_eq!(
            idle.changed_mask & CHANGED_PASSWORD,
            0,
            "username edit must not set CHANGED_PASSWORD"
        );

        idle.changed_mask = 0;
        crate::native_fields::simulate_native_change(
            &ctx,
            crate::native_fields::KEY_LOGIN_PASSWORD,
            "pwz",
        );
        draw_frame(&ctx, &mut idle, false, "", 4.0, vec![]);
        assert_eq!(idle.password, "pwz");
        assert!(idle.password_error.is_empty());
        assert_eq!(idle.changed_mask, CHANGED_PASSWORD);

        // Bottom row button taps queue their exact requests.
        for (label, which) in [
            (s.retry_restore_button, 0u8),
            (s.use_password_button, 1u8),
            (s.cert_entry_button, 2u8),
        ] {
            let mut m = valid_model();
            m.offline_restore = which != 2;
            draw_frame(&ctx, &mut m, false, "", 5.0, vec![]);
            let out = draw_frame(&ctx, &mut m, false, "", 5.1, vec![]);
            let pos = button_rect(&out, label).center();
            for ev in tap_events(pos) {
                draw_frame(&ctx, &mut m, false, "", 5.2, ev);
            }
            match which {
                0 => assert!(m.requests.retry_restore),
                1 => assert!(m.requests.use_password),
                _ => assert!(m.requests.open_cert),
            }
            assert!(!m.requests.cancel);
        }
    }

    #[test]
    fn login_strings_all_fields_zh_en_are_distinct_and_populated() {
        let zh = crate::login_strings::text_for(UiLang::Zh);
        let en = crate::login_strings::text_for(UiLang::En);
        for (a, b) in [
            (zh.login_button, en.login_button),
            (zh.show_password_label, en.show_password_label),
            (zh.hide_password_label, en.hide_password_label),
            (zh.offline_empty_title, en.offline_empty_title),
            (zh.reset_identity_ok, en.reset_identity_ok),
            (zh.cert_trusted_system, en.cert_trusted_system),
        ] {
            assert!(!a.is_empty() && !b.is_empty() && a != b);
        }
        assert_eq!(UiLang::from_en_flag(false).is_en(), false);
        assert_eq!(UiLang::from_en_flag(true).is_en(), true);
    }
}
