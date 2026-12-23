//! Modal dialogs and per-frame UI tail for sign-in, certificate trust, sign-out
//! confirmation and device-identity reset.
//!
//! Every modal uses a fixed width, a fixed-height scroll viewport for body
//! details/errors, and fixed-height (48dp) bottom action slots. Button `y`
//! positions therefore never move when probe results, pin state or error text
//! change, and every touch target is >=48dp.

use eframe::egui;
use egui::{Align, Align2, Color32, Layout, Order, RichText, Sense, Stroke, vec2};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

use crate::auth_flow::strings_for;
use crate::cert_pin::{self, CertProbeError, ServerCertInfo};
use crate::login_strings::LoginStrings;
use crate::{ControllerApp, Screen, mpsc, runtime, ui};

const MODAL_WIDTH: f32 = 348.0;
const ACTION_HEIGHT: f32 = 48.0;
const ACTION_GAP: f32 = 8.0;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn lang_now() -> farwing_client_core::i18n::Language {
    farwing_client_core::i18n::language()
}

/// Drop egui's undo/redo history for the password field so Ctrl+Z (or long
/// press undo) after logout/restore failure/privacy clear cannot restore a
/// cleared password.
pub(crate) fn clear_password_undoer(ctx: &egui::Context) {
    let id = ui::login::password_field_id();
    if let Some(mut state) = egui::widgets::text_edit::TextEditState::load(ctx, id) {
        state.clear_undoer();
        state.store(ctx, id);
    }
}

fn dialog_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(ui::theme::SURFACE)
        .stroke(Stroke::new(1.0, ui::theme::LINE))
        .corner_radius(ui::theme::PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(18, 16))
}

fn modal_width(ctx: &egui::Context) -> f32 {
    (ctx.content_rect().width() - 32.0)
        .min(MODAL_WIDTH)
        .max(248.0)
}

fn modal_body_height(ctx: &egui::Context, max_height: f32) -> f32 {
    (ctx.content_rect().height() - 300.0).clamp(96.0, max_height)
}

fn modal_title(ui: &mut egui::Ui, title: &str) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, 32.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .size(ui::theme::DIALOG_TITLE - 2.0)
                        .strong()
                        .color(ui::theme::TEXT),
                )
                .truncate(),
            )
            .on_hover_text(title);
        },
    );
}

fn body_scroll(
    ui: &mut egui::Ui,
    salt: &'static str,
    height: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.spacing_mut().item_spacing = vec2(0.0, 6.0);
    egui::ScrollArea::vertical()
        .id_salt((salt, "scroll"))
        .auto_shrink([false, false])
        .max_height(height)
        .show(&mut child, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
            add(ui);
        });
    ui.add_space(ACTION_GAP);
}

fn action_slot(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, ACTION_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing = vec2(ACTION_GAP, 0.0);
            ui.spacing_mut().interact_size.y = ACTION_HEIGHT;
            content(ui);
        },
    );
    ui.add_space(ACTION_GAP);
}

fn plain_action_button(ui: &mut egui::Ui, label: &str, size: egui::Vec2) -> egui::Response {
    controls_button(ui, label, size, false)
}

fn accent_action_button(ui: &mut egui::Ui, label: &str, size: egui::Vec2) -> egui::Response {
    controls_button(ui, label, size, true)
}

fn controls_button(
    ui: &mut egui::Ui,
    label: &str,
    size: egui::Vec2,
    primary: bool,
) -> egui::Response {
    let fill = if primary {
        ui::theme::ACCENT
    } else {
        ui::theme::SIDEBAR
    };
    let text_color = if primary {
        Color32::WHITE
    } else {
        ui::theme::TEXT
    };
    let response = ui.add_sized(
        size,
        egui::Button::new(
            RichText::new(label)
                .size(ui::theme::SMALL)
                .color(text_color)
                .strong(),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0, ui::theme::LINE))
        .corner_radius(ui::theme::CONTROL_RADIUS)
        .truncate(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
}

fn body_label(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(ui::theme::SMALL).color(color)).wrap());
}

fn body_mono(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(ui::theme::SMALL)
                .monospace()
                .color(color),
        )
        .wrap(),
    );
}

impl ControllerApp {
    fn current_login_strings(&self) -> &'static LoginStrings {
        strings_for(lang_now())
    }

    /// Open the certificate card from the sign-in card's certificate entry.
    pub(crate) fn open_cert_dialog_for_form(&mut self) {
        let address = if self.form.server.trim().is_empty() {
            self.preferences.last_server.clone()
        } else {
            self.form.server.clone()
        };
        self.open_cert_dialog_with(address, None, None);
    }

    pub(crate) fn open_cert_dialog_with(
        &mut self,
        address: String,
        expected_override: Option<String>,
        info: Option<ServerCertInfo>,
    ) {
        let s = self.current_login_strings();
        self.confirm_reset_identity = false;
        self.confirm_sign_out = false;
        self.cert_dialog_open = true;
        self.form.show_password = false;
        self.close_cert_probe();
        self.cert_card_error.clear();
        match cert_pin::canonical_origin(&address) {
            Ok(origin) => {
                self.cert_card_expected_pin = expected_override
                    .or_else(|| self.preferences.pin_for(&origin).map(str::to_owned));
                self.cert_card_origin = origin;
                self.cert_card_info = info;
                if self.cert_card_info.is_none() {
                    self.start_cert_probe();
                }
            }
            Err(_) => {
                self.cert_card_origin = address.trim().to_owned();
                self.cert_card_expected_pin = expected_override;
                self.cert_card_info = None;
                self.cert_card_error = s.server_address_invalid.to_owned();
                self.cert_card_probing = false;
            }
        }
    }

    pub(crate) fn close_cert_dialog(&mut self) {
        self.cert_dialog_open = false;
        self.confirm_reset_identity = false;
        self.close_cert_probe();
    }

    fn close_cert_probe(&mut self) {
        self.cert_probe_gen = self.cert_probe_gen.wrapping_add(1);
        if let Some(cancel) = self.probe_cancel.take() {
            cancel.cancel();
        }
        if let Some(task) = self.probe_task.take() {
            task.abort();
        }
        self.probe_rx = None;
        self.cert_card_probing = false;
    }

    pub(crate) fn start_cert_probe(&mut self) {
        let s = self.current_login_strings();
        self.close_cert_probe();
        let Ok(origin) = cert_pin::canonical_origin(&self.cert_card_origin) else {
            self.cert_card_info = None;
            self.cert_card_error = s.server_address_invalid.to_owned();
            return;
        };
        self.cert_card_origin = origin.clone();
        self.cert_card_expected_pin = self
            .cert_card_expected_pin
            .clone()
            .or_else(|| self.preferences.pin_for(&origin).map(str::to_owned));
        self.cert_card_probing = true;
        self.cert_card_error.clear();
        self.cert_probe_gen = self.cert_probe_gen.wrapping_add(1);
        let generation = self.cert_probe_gen;
        let cancel = CancellationToken::new();
        self.probe_cancel = Some(cancel.clone());
        let (sender, receiver) = mpsc::channel();
        self.probe_rx = Some(receiver);
        self.probe_task = Some(runtime().spawn(async move {
            let result = cert_pin::probe_server_cert(&origin, &cancel).await;
            let _ = sender.send((generation, origin, result));
        }));
    }

    /// Explicit user trust decision: persists the probed certificate's SHA-256
    /// under the canonical origin in `Preferences` and saves to disk. This is
    /// the ONLY place a pin is written (besides `Preferences::set_pin_for` in
    /// tests); merely probing never writes a pin.
    pub(crate) fn trust_cert_for_card(&mut self) -> bool {
        let s = self.current_login_strings();
        let Some(info) = self.cert_card_info.clone() else {
            self.cert_card_error = s.cert_probe_failed.to_owned();
            return false;
        };
        match self
            .preferences
            .set_pin_for(&self.cert_card_origin, &info.sha256)
        {
            Ok(origin) => {
                self.save_preferences();
                self.cert_card_expected_pin = self.preferences.pin_for(&origin).map(str::to_owned);
                self.cert_dialog_open = false;
                self.confirm_reset_identity = false;
                self.close_cert_probe();
                self.login_error.clear();
                self.form.notice = s.cert_pin_saved_hint.to_owned();
                true
            }
            Err(error) => {
                log::warn!("could not store certificate pin: {error:#}");
                self.cert_card_error = s.cert_probe_failed.to_owned();
                false
            }
        }
    }

    pub(crate) fn remove_pin_for_card(&mut self) {
        self.preferences.remove_pin_for(&self.cert_card_origin);
        self.save_preferences();
        self.cert_card_expected_pin = self
            .preferences
            .pin_for(&self.cert_card_origin)
            .map(str::to_owned);
        self.login_error.clear();
    }

    /// Reset local device identity (`device-key`, session token, `device_id`
    /// and server binding) as the last-resort recovery for broken keys.
    pub(crate) fn confirm_reset_identity_now(&mut self) {
        let s = self.current_login_strings();
        self.persist_draft();
        let result =
            crate::net::reset_local_identity(self.data_dir.as_deref(), self.secrets.as_ref());
        match result {
            Ok(()) => {
                self.sign_out_keeping_transport();
                self.preferences.sign_out_with(self.secrets.as_ref());
                self.save_preferences();
                let server = self.preferences.last_server.clone();
                let username = self.preferences.last_username.clone();
                self.form.server = server;
                self.form.username = username;
                self.refresh_server_origin_hint();
                self.close_cert_dialog();
                self.confirm_reset_identity = false;
                self.login_error.clear();
                self.form.notice = s.reset_identity_done.to_owned();
            }
            Err(error) => {
                log::warn!("reset local identity failed: {error:#}");
                self.confirm_reset_identity = false;
                self.cert_dialog_open = true;
                self.cert_card_error = s.reset_identity_failed.to_owned();
            }
        }
    }

    /// Background receivers owned by dialogs/presence/logout (kept separate
    /// from login/restore/refresh in `lib.rs`).
    pub(crate) fn poll_auth_dialogs(&mut self) {
        let s = self.current_login_strings();
        let probe_polled = self.probe_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(polled) = probe_polled {
            match polled {
                Ok((generation, origin, result)) => {
                    if generation == self.cert_probe_gen {
                        self.probe_rx = None;
                        self.probe_task = None;
                        self.probe_cancel = None;
                        self.cert_card_probing = false;
                        match result {
                            Ok(info) => {
                                self.cert_card_info = Some(info);
                                self.cert_card_error.clear();
                                self.cert_card_expected_pin =
                                    self.preferences.pin_for(&origin).map(str::to_owned);
                            }
                            Err(CertProbeError::Cancelled) => {}
                            Err(CertProbeError::Timeout) => {
                                self.cert_card_error = s.cert_probe_timeout.to_owned();
                            }
                            Err(_) => {
                                self.cert_card_error = s.cert_probe_failed.to_owned();
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.probe_rx = None;
                    self.probe_task = None;
                    self.probe_cancel = None;
                    if self.cert_card_probing {
                        self.cert_card_probing = false;
                        self.cert_card_error = s.cert_probe_failed.to_owned();
                    }
                }
            }
        }

        let logout_polled = self.logout_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(polled) = logout_polled {
            match polled {
                Ok((generation, confirmed)) => {
                    self.logout_rx = None;
                    if generation == self.logout_gen && !confirmed && self.screen == Screen::SignIn
                    {
                        self.form.notice = s.logout_server_unconfirmed.to_owned();
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.logout_rx = None;
                    if self.screen == Screen::SignIn && self.form.notice.is_empty() {
                        self.form.notice = s.logout_server_unconfirmed.to_owned();
                    }
                }
            }
        }

        // NOTE: tokio `watch::Receiver::has_changed` returns `Err(RecvError)`
        // as soon as ALL senders drop, even if a final value (`AuthExpired`
        // sent right before `presence_loop` exits) has not been read yet.
        // Drain that unseen final value via `borrow_and_update` before retiring
        // a closed receiver so session expiry is never lost to that race.
        let mut presence_latest = None;
        let mut clear_presence_rx = false;
        if let Some(rx) = self.presence_rx.as_mut() {
            loop {
                match rx.has_changed() {
                    Ok(true) => presence_latest = Some(*rx.borrow_and_update()),
                    Ok(false) => break,
                    Err(_) => {
                        presence_latest = Some(*rx.borrow_and_update());
                        clear_presence_rx = true;
                        break;
                    }
                }
            }
        }
        if clear_presence_rx {
            self.presence_rx = None;
        }
        if let Some(status) = presence_latest {
            match status {
                crate::auth_flow::PresenceStatus::AuthExpired => {
                    self.expire_session_to_sign_in(s.session_expired.to_owned());
                }
                crate::auth_flow::PresenceStatus::Online => {
                    self.online
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                    if self.offline_mode {
                        self.offline_mode = false;
                        self.start_refresh();
                    }
                }
                crate::auth_flow::PresenceStatus::Connecting
                | crate::auth_flow::PresenceStatus::Offline => {}
            }
        }
    }

    /// Runs at the end of `ControllerApp::ui` after `pages.rs` screens have
    /// drawn: input-clears `login_error`, executes queued `form.requests`,
    /// and renders modal dialogs / link-error overlay.
    pub(crate) fn handle_auth_ui_tail(&mut self, ctx: &egui::Context) {
        let mask = std::mem::take(&mut self.form.changed_mask);
        if mask != 0 {
            self.login_error.clear();
            self.form.notice.clear();
            if mask & ui::login::CHANGED_SERVER != 0 {
                self.form.server_error.clear();
                self.form.offline_restore = false;
                self.auth_auto_retry_at = None;
                self.refresh_server_origin_hint();
            }
            if mask & ui::login::CHANGED_USERNAME != 0 {
                self.form.username_error.clear();
            }
            if mask & ui::login::CHANGED_PASSWORD != 0 {
                self.form.password_error.clear();
            }
        }

        let requests = std::mem::take(&mut self.form.requests);
        if requests.cancel {
            self.cancel_auth();
        }
        if requests.retry_restore {
            self.form.offline_restore = false;
            self.login_error.clear();
            self.start_restore();
        }
        if requests.use_password {
            self.form.offline_restore = false;
            self.login_error.clear();
            self.form.notice.clear();
            self.auth_auto_retry_at = None;
            let password_id = ui::login::password_field_id();
            ctx.memory_mut(|m| m.request_focus(password_id));
            crate::native_fields::request_focus(ctx, crate::native_fields::KEY_LOGIN_PASSWORD);
        }
        if requests.open_cert {
            self.open_cert_dialog_for_form();
        }

        if self.confirm_sign_out && self.cert_dialog_open {
            self.close_cert_dialog();
        }

        if !self.link_error.is_empty() {
            self.draw_link_error_overlay(ctx);
        }

        if self.cert_dialog_open {
            self.draw_cert_modal(ctx);
        }
        if self.confirm_reset_identity {
            self.draw_reset_identity_modal(ctx);
        }
        if self.confirm_sign_out {
            self.draw_sign_out_modal(ctx);
        }

        if self.cert_dialog_open || self.confirm_reset_identity || self.confirm_sign_out {
            let password_id = ui::login::password_field_id();
            ctx.memory_mut(|m| m.surrender_focus(password_id));
            self.overlay_bridge.hide_local_keyboard(ctx);
        }
    }

    fn draw_link_error_overlay(&mut self, ctx: &egui::Context) {
        let s = self.current_login_strings();
        let mut dismiss = false;
        egui::Area::new(egui::Id::new("yonder-link-error-overlay"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 12.0))
            .show(ctx, |ui| {
                let width = modal_width(ctx);
                dialog_frame().show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    body_label(ui, &self.link_error, ui::theme::RED);
                    ui.allocate_ui_with_layout(
                        vec2(width, ACTION_HEIGHT),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            if plain_action_button(
                                ui,
                                s.cert_close_button,
                                vec2(96.0, ACTION_HEIGHT),
                            )
                            .clicked()
                            {
                                dismiss = true;
                            }
                        },
                    );
                });
            });
        if dismiss {
            self.link_error.clear();
        }
    }

    fn draw_sign_out_modal(&mut self, ctx: &egui::Context) {
        let s = self.current_login_strings();
        let width = modal_width(ctx);
        let mut cancel = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("yonder-sign-out-confirm"))
            .frame(dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_min_width(width);
                ui.set_max_width(width);
                modal_title(ui, s.logout_confirm_title);
                body_scroll(ui, "sign-out", 88.0, |ui| {
                    body_label(ui, s.logout_confirm_body, ui::theme::TEXT);
                });
                action_slot(ui, |ui| {
                    let half = (ui.available_width() - ACTION_GAP) / 2.0;
                    if plain_action_button(ui, s.cancel_button, vec2(half, ACTION_HEIGHT)).clicked()
                    {
                        cancel = true;
                    }
                    if accent_action_button(ui, s.logout_confirm_ok, vec2(half, ACTION_HEIGHT))
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if modal.backdrop_response.clicked() || cancel {
            self.confirm_sign_out = false;
        } else if confirm {
            self.confirm_sign_out = false;
            self.confirm_sign_out_now();
        }
    }

    fn draw_reset_identity_modal(&mut self, ctx: &egui::Context) {
        let s = self.current_login_strings();
        let width = modal_width(ctx);
        let body_h = modal_body_height(ctx, 160.0);
        let mut cancel = false;
        let mut confirm = false;
        let modal = egui::Modal::new(egui::Id::new("yonder-reset-identity-confirm"))
            .frame(dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_min_width(width);
                ui.set_max_width(width);
                modal_title(ui, s.reset_identity_confirm_title);
                body_scroll(ui, "reset-identity", body_h, |ui| {
                    body_label(ui, s.reset_identity_confirm_body, ui::theme::TEXT);
                    body_label(ui, s.reset_identity_hint, ui::theme::MUTED);
                });
                action_slot(ui, |ui| {
                    let half = (ui.available_width() - ACTION_GAP) / 2.0;
                    if plain_action_button(ui, s.cancel_button, vec2(half, ACTION_HEIGHT)).clicked()
                    {
                        cancel = true;
                    }
                    if accent_action_button(ui, s.reset_identity_ok, vec2(half, ACTION_HEIGHT))
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if modal.backdrop_response.clicked() || cancel {
            self.confirm_reset_identity = false;
        } else if confirm {
            self.confirm_reset_identity_now();
        }
    }

    fn draw_cert_modal(&mut self, ctx: &egui::Context) {
        let s = self.current_login_strings();
        let width = modal_width(ctx);
        let body_h = modal_body_height(ctx, 280.0);
        let origin_display = if self.cert_card_origin.is_empty() {
            self.form.server.clone()
        } else {
            self.cert_card_origin.clone()
        };
        let mut close_clicked = false;
        let mut probe_clicked = false;
        let mut trust_clicked = false;
        let mut remove_clicked = false;
        let mut reset_clicked = false;

        let modal = egui::Modal::new(egui::Id::new("yonder-cert-security-modal"))
            .frame(dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.set_min_width(width);
                ui.set_max_width(width);
                modal_title(ui, s.cert_dialog_title);

                body_scroll(ui, "cert-card", body_h, |ui| {
                    body_label(ui, s.cert_origin_label, ui::theme::MUTED);
                    body_label(ui, &origin_display, ui::theme::TEXT);

                    if self.cert_card_probing {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(16.0).color(ui::theme::MUTED));
                            body_label(ui, s.cert_probing, ui::theme::MUTED);
                        });
                    }

                    if let Some(info) = &self.cert_card_info {
                        body_label(ui, s.cert_sha_label, ui::theme::MUTED);
                        body_mono(
                            ui,
                            &cert_pin::format_fingerprint(&info.sha256),
                            ui::theme::TEXT,
                        );
                        body_label(ui, s.cert_subject_label, ui::theme::MUTED);
                        body_label(ui, &info.subject, ui::theme::TEXT);
                        body_label(ui, s.cert_issuer_label, ui::theme::MUTED);
                        body_label(ui, &info.issuer, ui::theme::TEXT);
                        body_label(ui, s.cert_validity_label, ui::theme::MUTED);
                        body_label(ui, &info.validity_text(), ui::theme::TEXT);
                        if !info.valid_at(now_unix_secs()) {
                            body_label(ui, s.cert_expired_warn, ui::theme::RED);
                        }
                        body_label(ui, s.cert_trust_label, ui::theme::MUTED);
                        body_label(
                            ui,
                            if info.trusted_by_system {
                                s.cert_trusted_system
                            } else {
                                s.cert_untrusted_system
                            },
                            if info.trusted_by_system {
                                ui::theme::GREEN
                            } else {
                                ui::theme::AMBER
                            },
                        );
                    }

                    body_label(ui, s.cert_saved_pin_label, ui::theme::MUTED);
                    if let Some(expected) = &self.cert_card_expected_pin {
                        body_mono(ui, &cert_pin::format_fingerprint(expected), ui::theme::TEXT);
                        body_label(ui, s.cert_pin_present_note, ui::theme::MUTED);
                        if let Some(info) = &self.cert_card_info {
                            let matches = info.matches_pin(expected);
                            body_label(
                                ui,
                                if matches {
                                    s.cert_pin_match
                                } else {
                                    s.cert_pin_mismatch
                                },
                                if matches {
                                    ui::theme::GREEN
                                } else {
                                    ui::theme::RED
                                },
                            );
                        }
                    } else {
                        body_label(ui, s.cert_no_pin_note, ui::theme::MUTED);
                    }

                    if !self.cert_card_error.is_empty() {
                        body_label(ui, &self.cert_card_error, ui::theme::RED);
                    }

                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);
                    body_label(ui, s.reset_identity_hint, ui::theme::MUTED);
                    if plain_action_button(
                        ui,
                        s.reset_identity_button,
                        vec2(ui.available_width(), ACTION_HEIGHT),
                    )
                    .clicked()
                    {
                        reset_clicked = true;
                    }
                });

                // Three fixed 48dp bottom slots: never added or removed, only
                // enabled/disabled or relabelled, so button y never shifts.
                let has_info = self.cert_card_info.is_some() && !self.cert_card_probing;
                let primary_label = if self.cert_card_expected_pin.is_some() {
                    s.update_pin_button
                } else {
                    s.trust_cert_button
                };
                action_slot(ui, |ui| {
                    ui.add_enabled_ui(has_info, |ui| {
                        if accent_action_button(
                            ui,
                            primary_label,
                            vec2(ui.available_width(), ACTION_HEIGHT),
                        )
                        .clicked()
                        {
                            trust_clicked = true;
                        }
                    });
                });
                action_slot(ui, |ui| {
                    let half = (ui.available_width() - ACTION_GAP) / 2.0;
                    ui.add_enabled_ui(!self.cert_card_probing, |ui| {
                        if plain_action_button(ui, s.cert_reprobe_button, vec2(half, ACTION_HEIGHT))
                            .clicked()
                        {
                            probe_clicked = true;
                        }
                    });
                    if plain_action_button(ui, s.cert_close_button, vec2(half, ACTION_HEIGHT))
                        .clicked()
                    {
                        close_clicked = true;
                    }
                });
                action_slot(ui, |ui| {
                    ui.add_enabled_ui(self.cert_card_expected_pin.is_some(), |ui| {
                        if plain_action_button(
                            ui,
                            s.remove_pin_button,
                            vec2(ui.available_width(), ACTION_HEIGHT),
                        )
                        .clicked()
                        {
                            remove_clicked = true;
                        }
                    });
                });
            });

        if modal.backdrop_response.clicked() || close_clicked {
            self.close_cert_dialog();
        } else {
            if probe_clicked {
                self.start_cert_probe();
            }
            if trust_clicked {
                self.trust_cert_for_card();
            }
            if remove_clicked {
                self.remove_pin_for_card();
            }
            if reset_clicked {
                self.confirm_reset_identity = true;
            }
        }
    }
}

/// Small helper used by tests to run the modal frame directly with a fixed
/// screen rect without constructing a full eframe window.
#[cfg(test)]
pub(crate) fn draw_modals_for_test(app: &mut ControllerApp, ctx: &egui::Context) {
    app.handle_auth_ui_tail(ctx);
}
