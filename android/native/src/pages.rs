//! The app's pages: what `ControllerApp` puts on screen for each [`Screen`].
//!
//! Each page is the desktop's counterpart in touch form — the sign-in card, the
//! device list, a device's page, the viewer and the viewing settings — and
//! keeps its fixed header outside its scrolling body, so a long list cannot
//! push the controls off the top of a phone.

use crate::ui::theme::pal;
use crate::ui::transport::{Model, Tier, Weak};
use eframe::egui;
use farwing_protocol::session::{Quality, StreamSettings};

use crate::session::Picture;
use crate::ui;

impl crate::ControllerApp {
    pub(crate) fn sign_in_screen(&mut self, ui: &mut egui::Ui) {
        let bounds = ui.available_rect_before_wrap();
        ui.painter().rect_filled(bounds, 0.0, pal().bg);
        ui::login::card(ui, |ui| {
            let action = ui::login::form(
                ui,
                &mut self.form,
                self.busy || self.restoring,
                &self.login_error,
            );
            if self.restoring {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0));
                    ui.label(
                        egui::RichText::new(
                            crate::login_strings::text_for(
                                crate::login_strings::UiLang::from_en_flag(
                                    !crate::i18n::lang().is_zh(),
                                ),
                            )
                            .stage_restoring,
                        )
                        .size(ui::theme::SMALL)
                        .color(pal().muted),
                    );
                });
            }
            if action.submit {
                self.start_login();
            }
        });
    }

    pub(crate) fn devices_screen(&mut self, ui: &mut egui::Ui) {
        let online = self.online.load(std::sync::atomic::Ordering::Relaxed);
        if online && self.last_refresh.elapsed() > std::time::Duration::from_secs(5) {
            self.start_refresh();
        }
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let mut header = ui::devices::ListAction::default();
                egui::Panel::top("devices-header")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        let last_synced_text = if self.preferences.last_synced_at > 0 {
                            crate::cert_pin::format_unix_minutes(self.preferences.last_synced_at)
                        } else {
                            String::new()
                        };
                        let header_status = if !online || self.offline_mode {
                            if last_synced_text.is_empty() {
                                self.status.clone()
                            } else {
                                let lang = farwing_client_core::i18n::language();
                                let s = crate::auth_flow::strings_for(lang);
                                (s.offline_cached_banner)(&last_synced_text)
                            }
                        } else {
                            self.status.clone()
                        };
                        header = ui::devices::header(
                            ui,
                            self.devices.len(),
                            online,
                            self.refreshing,
                            &header_status,
                        );
                    });
                let mut list = ui::devices::ListAction::default();
                ui::controls::page_scroll("devices").show(ui, |ui| {
                    let last_synced_text = if self.preferences.last_synced_at > 0 {
                        crate::cert_pin::format_unix_minutes(self.preferences.last_synced_at)
                    } else {
                        String::new()
                    };
                    list = ui::devices::list_with_options(
                        ui,
                        &self.devices,
                        online,
                        &self.list_error,
                        self.refreshing,
                        self.devices_loaded_once,
                        &last_synced_text,
                    );
                });
                if let Some(id) = list.open {
                    self.pending_link = None;
                    self.open = Some(id);
                    self.screen = crate::Screen::Device;
                }
                if header.sign_out {
                    self.sign_out();
                }
                if header.refresh || list.refresh {
                    self.start_refresh();
                }
            });
    }

    pub(crate) fn device_screen(&mut self, ui: &mut egui::Ui) {
        let Some(device) = self.open_device() else {
            self.screen = crate::Screen::Devices;
            return;
        };
        let online = self.online.load(std::sync::atomic::Ordering::Relaxed);
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let mut action = ui::devices::DetailAction::default();
                egui::Panel::top("device-detail-header")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        action = ui::devices::detail_header(ui, self.refreshing);
                    });
                if self.file_manager.is_some() {
                    let language_en = matches!(
                        farwing_client_core::i18n::language(),
                        farwing_client_core::i18n::Language::En
                    );
                    let mut back_to_session = false;
                    let mut disconnect = false;
                    egui::Panel::bottom("device-background-session-bar")
                        .frame(
                            egui::Frame::new()
                                .fill(pal().sidebar)
                                .inner_margin(egui::Margin::symmetric(12, 10)),
                        )
                        .show(ui, |ui| {
                            ui.label(if language_en {
                                "Session kept for background transfers"
                            } else {
                                crate::i18n::settings::settings_t(crate::i18n::lang())
                                    .bg_transfer_continues
                            });
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(if language_en {
                                            "Back to session"
                                        } else {
                                            crate::i18n::files::t(crate::i18n::lang())
                                                .back_to_session
                                        })
                                        .min_size(egui::vec2(120.0, 48.0)),
                                    )
                                    .clicked()
                                {
                                    back_to_session = true;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(if language_en {
                                            "Disconnect session"
                                        } else {
                                            crate::i18n::settings::settings_t(crate::i18n::lang())
                                                .disconnect_session
                                        })
                                        .min_size(egui::vec2(120.0, 48.0)),
                                    )
                                    .clicked()
                                {
                                    disconnect = true;
                                }
                            });
                        });
                    if back_to_session {
                        self.stop_input();
                        if self.video.is_some() {
                            self.screen = crate::Screen::Viewer;
                        }
                        self.chrome.show();
                    }
                    if disconnect {
                        let ctx = ui.ctx().clone();
                        self.request_leave_session(crate::back::LeaveTarget::Device, &ctx);
                    }
                }
                let mut page = ui::devices::DetailPage::default();
                ui::controls::page_scroll("device-detail").show(ui, |ui| {
                    page = ui::devices::detail_body(
                        ui,
                        &device,
                        online,
                        &self.list_error,
                        &self.session_status,
                        self.connecting,
                    );
                });
                if action.back {
                    let ctx = ui.ctx().clone();
                    self.perform_back(&ctx);
                    return;
                }
                if action.refresh {
                    self.start_refresh();
                }
                if page.control {
                    self.start_connect(crate::SessionMode::Control);
                }
                if page.watch {
                    self.start_connect(crate::SessionMode::Watch);
                }
                if page.settings {
                    self.settings_subpage = None;
                    self.screen = crate::Screen::ViewingSettings;
                }
                if page.files {
                    self.start_connect(crate::SessionMode::Watch);
                    if self.connecting {
                        self.pending_open_files = true;
                    }
                }
            });
    }

    /// The viewer: the picture fills the panel, and the controls float over it
    /// so the picture is never pushed under a scrolled page.
    pub(crate) fn viewer_screen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal().bg))
            .show(ui, |ui| {
                let mut action = ui::viewer::ViewerAction::default();
                let transport = self.transport.clone();
                let state = transport.as_ref().and_then(|transport| transport.state());
                let summary = transport_summary(state.as_ref());
                let limit = state
                    .as_ref()
                    .and_then(|state| state.limits.as_ref())
                    .map(|limits| {
                        crate::i18n::settings::fmt_limit_short(
                            crate::i18n::lang(),
                            tier_view(limits.max_quality().session()).label(),
                        )
                    })
                    .unwrap_or_default();
                let held = state
                    .as_ref()
                    .and_then(|state| state.settings)
                    .map(|settings| tier_view(settings.quality().session()))
                    .unwrap_or_else(|| tier_view(self.stream_for_open_device().quality));
                let alias = self
                    .open_device()
                    .map(|device| device.alias)
                    .unwrap_or_default();
                let token = self.control.clone();
                if let Some(control) = &token {
                    control.settle_turn();
                    if control.state() == crate::control::State::Holding {
                        self.poll_editor(ui.ctx(), control);
                    } else {
                        self.editor = None;
                        self.typing.clear();
                        control.clear_keyboard_queue();
                        self.latched.clear();
                    }
                }
                let error = String::new();
                let typing = ui::panels::Typing::of(self.preferences.direct_typing);
                let control = ui::viewer::Control {
                    state: token
                        .as_ref()
                        .map(|control| match control.state() {
                            crate::control::State::Viewing | crate::control::State::Refused(_) => {
                                ui::viewer::ControlState::Viewing
                            }
                            crate::control::State::Asking => ui::viewer::ControlState::Asking,
                            crate::control::State::Holding => ui::viewer::ControlState::Holding,
                        })
                        .unwrap_or(ui::viewer::ControlState::Viewing),
                    granted: token.as_ref().is_none_or(|control| control.granted()),
                    held_by: token.as_ref().and_then(|control| control.held_by()),
                    mode: self.gesture.mode(),
                };
                let preview_zoom = self.viewer.viewport.zoom;
                let mut tapped = false;
                let stats = self
                    .counters
                    .as_ref()
                    .filter(|_| self.chrome.visible())
                    .map(|counters| counters.hud(&self.latency))
                    .unwrap_or_default();
                let latched = self.latched.usages();
                let area = ui.available_rect_before_wrap();
                if self.annotation.is_none()
                    && let Some(handle) = self.stream_handle()
                {
                    self.annotation = Some(crate::annotation::AnnotationTool::new(handle));
                }
                if let Some(tool) = self.annotation.as_ref() {
                    tool.tick();
                }
                let ast = self.annotation.as_ref().map(|t| t.snapshot());
                let clipboard_card_open = self.clipboard_blocks_input();
                let drawing_overlay = self.annotation_open
                    && ast
                        .as_ref()
                        .is_some_and(|s| s.enabled || (s.toggling && s.supported));
                {
                    self.viewer.sync_screen(self.current_viewed_screen());
                    let gates = crate::input_router::OverlayInputs {
                        clipboard_overlay: clipboard_card_open,
                        drawing_overlay,
                        sheet_open: self.viewer.sheet_open(),
                    };
                    let modal_block = self.remote_input_modal_open();
                    let hard_overlay = gates.blocks_remote_input() || modal_block;
                    self.viewer_overlay_blocked = gates.blocks_remote_input();
                    if let Some(channel) = token.as_ref() {
                        channel.set_input_blocked(hard_overlay);
                    }
                    let control_holding = control.holding();
                    let is_trackpad = control.mode == ui::gesture::Mode::Trackpad;
                    if let Some(channel) = token.as_ref() {
                        channel.sync_trackpad_cursor_policy(control_holding && is_trackpad);
                    }
                    let raw_batch = self.take_raw_batch();
                    if let Some(params) = raw_batch.params {
                        self.trackpad.set_touch_params(params);
                    }
                    if raw_batch.overflowed {
                        self.release_remote_inputs();
                    }
                    let tp_drive = is_trackpad && !hard_overlay;
                    if !tp_drive {
                        let rel = self.trackpad.release();
                        if !rel.is_empty()
                            && let Some(channel) = token.as_ref()
                        {
                            channel.send_actions(&rel);
                        }
                    }
                    if self
                        .remote_input_gate
                        .update(crate::control::InputGateState {
                            overlay_blocked: gates.blocks_external_keyboard() || modal_block,
                            control_holding,
                        })
                    {
                        self.release_remote_inputs();
                    }
                    // Non-modal remote bar touch rects (Java bar + egui status strip):
                    // recorded BEFORE `picture` so `drive` and trackpad mark touches
                    // inside them as `UiHud` (never forwarded to the host).
                    let mut remote_bar_and_strip: Option<(egui::Rect, egui::Rect)> = None;
                    if let Some(editor) = self.editor.as_ref() {
                        let ppp = ui.ctx().pixels_per_point().max(0.01);
                        let insets_pt = &self.overlay_bridge.insets;
                        let default_bottom =
                            area.bottom() - insets_pt.bottom_chrome_margin(true).max(0.0);
                        let bar_rect = editor
                            .bar_bounds_px()
                            .map(|b| {
                                egui::Rect::from_min_max(
                                    egui::pos2(
                                        (b[0] as f32 / ppp).max(area.left()),
                                        (b[1] as f32 / ppp).max(area.top()),
                                    ),
                                    egui::pos2(
                                        (b[2] as f32 / ppp).min(area.right()),
                                        (b[3] as f32 / ppp).min(area.bottom()),
                                    ),
                                )
                            })
                            .filter(|r| r.is_positive())
                            .unwrap_or_else(|| {
                                let top = (default_bottom - 150.0).max(area.top());
                                egui::Rect::from_min_max(
                                    egui::pos2(area.left(), top),
                                    egui::pos2(area.right(), default_bottom.max(top + 1.0)),
                                )
                            });
                        let strip_bottom = (bar_rect.top() - 4.0).max(area.top() + 48.0);
                        let strip_rect = egui::Rect::from_min_max(
                            egui::pos2(area.left() + 8.0, strip_bottom - 48.0),
                            egui::pos2(area.right() - 8.0, strip_bottom),
                        );
                        crate::native_fields::set_extra_block_rects(
                            ui.ctx(),
                            vec![bar_rect, strip_rect],
                        );
                        let (bm, lg, rg) = crate::native_fields::hud_margins(ui.ctx());
                        let hud_bottom = bm.max(area.bottom() - strip_rect.top() + 4.0);
                        crate::native_fields::set_hud_margins(ui.ctx(), hud_bottom, lg, rg);
                        remote_bar_and_strip = Some((bar_rect, strip_rect));
                    }
                    let mut send = |actions: &[ui::gesture::Action]| {
                        if let Some(control) = token.as_ref() {
                            control.send_actions(actions);
                        }
                    };
                    let capsule_view = self.capsule_view_for_app(self.chrome.visible());
                    ui::viewer::set_capsule_overlay(ui.ctx(), capsule_view);
                    ui::notices_ui::set_notice_overlay_items(
                        ui.ctx(),
                        crate::build_notice_items(&self.notices, crate::notice_lang()),
                    );
                    {
                        let astate = self.audio.state();
                        ui::viewer::set_audio_badges_input(
                            ui.ctx(),
                            ui::viewer::AudioBadgesInput {
                                mic_on: astate.mic_enabled
                                    || astate.mic_capturing
                                    || astate.mic_remote_active,
                                mic_starting: astate.mic_pending,
                                mic_waiting_perm: self.mic_perm.pending_mic_enable,
                                muted: astate.muted || astate.volume == 0,
                                zh: !crate::native_fields::lang_en(ui.ctx()),
                            },
                        );
                    }
                    ui::notices_ui::set_clipboard_overlay_model(
                        ui.ctx(),
                        self.clipboard_overlay_model(),
                    );
                    let active_transfers = self
                        .file_manager
                        .as_ref()
                        .map_or(0, |m| m.task_summary().active);
                    ui::viewer::set_transfer_badge_input(
                        ui.ctx(),
                        ui::viewer::TransferBadgeInput {
                            active: active_transfers,
                            zh: matches!(
                                farwing_client_core::i18n::language(),
                                farwing_client_core::i18n::Language::ZhCn
                            ),
                        },
                    );
                    ui::viewer::set_orientation_choice_for_ui(ui.ctx(), self.orientation_choice);
                    ui::viewer::set_a11y_panel_input(
                        ui.ctx(),
                        ui::viewer::A11yPanelInput {
                            can_remote_input: self.a11y_remote_input_ok(),
                            keyboard_open: self.editor.is_some(),
                        },
                    );
                    ui::viewer::picture(
                        ui,
                        &mut self.viewer,
                        ui::viewer::Picture {
                            texture: self.video_texture.as_ref(),
                            size: self.video_size,
                            connecting: self.connecting,
                            status: &self.session_status,
                            stats: &stats,
                            summary: &summary,
                            limit: &limit,
                            held,
                            typing,
                            error: &error,
                            chrome: self.chrome.visible(),
                            alias,
                            control,
                            zoom: preview_zoom,
                            smart_gestures: self.preferences.smart_gestures,
                            two_finger_right: self.preferences.two_finger_right,
                            haptics: self.preferences.gesture_haptics,
                            trackpad_sensitivity: self.preferences.trackpad_sensitivity,
                            trackpad_natural_scroll: self.preferences.trackpad_natural_scroll,
                            trackpad_accel: self.preferences.trackpad_accel,
                            latched: &latched,
                        },
                        &mut action,
                        &mut tapped,
                        if hard_overlay {
                            None
                        } else {
                            Some(&mut self.gesture)
                        },
                        if tp_drive {
                            Some(&mut self.trackpad)
                        } else {
                            None
                        },
                        if tp_drive { &raw_batch.events } else { &[] },
                        &mut send,
                    );
                    for a11y_act in ui::viewer::take_a11y_panel_actions(ui.ctx()) {
                        self.run_a11y_custom_action(a11y_act, ui.ctx());
                    }
                    if !action.notice_events.is_empty() {
                        let evs = std::mem::take(&mut action.notice_events);
                        self.handle_notice_ui_events(evs);
                    }
                    if !action.clipboard_events.is_empty() {
                        let evs = std::mem::take(&mut action.clipboard_events);
                        self.handle_clipboard_ui_events(evs);
                    }
                    if !action.audio_badge_events.is_empty() {
                        let evs = std::mem::take(&mut action.audio_badge_events);
                        for ev in evs {
                            self.handle_audio_badge_action(ev);
                        }
                    }
                    if let Some((_bar_rect, strip_rect)) = remote_bar_and_strip {
                        let status_text = token
                            .as_ref()
                            .map(|c| self.remote_keyboard_status_text(c, false))
                            .unwrap_or_default();
                        egui::Area::new(egui::Id::new("viewer-remote-status-strip"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(strip_rect.min)
                            .constrain(false)
                            .movable(false)
                            .show(ui.ctx(), |ui| {
                                ui.scope_builder(
                                    egui::UiBuilder::new()
                                        .max_rect(strip_rect)
                                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                                    |ui| {
                                        ui.painter().rect_filled(
                                            strip_rect,
                                            ui::theme::CONTROL_RADIUS,
                                            pal().sidebar,
                                        );
                                        ui.painter().rect_stroke(
                                            strip_rect,
                                            ui::theme::CONTROL_RADIUS,
                                            egui::Stroke::new(1.0, pal().line),
                                            egui::StrokeKind::Inside,
                                        );
                                        let text_w = (strip_rect.width() - 48.0 - 32.0).max(40.0);
                                        let text_rect = egui::Rect::from_min_size(
                                            egui::pos2(strip_rect.left() + 10.0, strip_rect.top()),
                                            egui::vec2(text_w, strip_rect.height()),
                                        );
                                        if !status_text.is_empty() && ui.is_rect_visible(text_rect)
                                        {
                                            let painter = ui.painter().with_clip_rect(text_rect);
                                            let galley = painter.layout(
                                                status_text,
                                                egui::FontId::proportional(ui::theme::SMALL),
                                                pal().text,
                                                text_w,
                                            );
                                            let ty = (text_rect.center().y - galley.size().y * 0.5)
                                                .max(text_rect.top() + 2.0);
                                            painter.galley(
                                                egui::pos2(text_rect.left(), ty),
                                                galley,
                                                pal().text,
                                            );
                                        }
                                        let btn_rect = egui::Rect::from_min_size(
                                            egui::pos2(
                                                strip_rect.right() - 48.0 - 8.0,
                                                strip_rect.top(),
                                            ),
                                            egui::vec2(48.0, 48.0),
                                        );
                                        let mut btn_ui =
                                            ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
                                        let clicked = btn_ui
                                            .put(
                                                btn_rect,
                                                egui::Button::new(
                                                    egui::RichText::new(
                                                        crate::i18n::settings::controls_t(
                                                            crate::i18n::lang(),
                                                        )
                                                        .retry,
                                                    )
                                                    .size(ui::theme::SMALL)
                                                    .color(pal().text),
                                                ),
                                            )
                                            .clicked();
                                        if clicked {
                                            if let (Some(control), Some(text)) =
                                                (token.as_ref(), self.last_retry_text.as_ref())
                                            {
                                                match control.enqueue_text(text) {
                                                    Ok(()) => {
                                                        self.notices.dismiss_key("input-send");
                                                    }
                                                    Err(e) => {
                                                        self.push_action_failure(
                                                        "input-send",
                                                        crate::notices::NoticeLevel::Warning,
                                                        crate::notices::NoticeCode::InputSendFailed,
                                                        e.text(),
                                                        None,
                                                    );
                                                    }
                                                }
                                            }
                                            self.chrome.hold();
                                            ui.ctx().request_repaint();
                                        }
                                    },
                                );
                            });
                    }
                }

                for h in action.haptic_events.drain(..) {
                    if !action.toggle_haptics {
                        crate::haptics::perform(h);
                    }
                }
                if action.toggle_smart_gestures {
                    self.preferences.smart_gestures = !self.preferences.smart_gestures;
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.toggle_two_finger_right {
                    self.preferences.two_finger_right = !self.preferences.two_finger_right;
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.toggle_haptics {
                    self.preferences.gesture_haptics = !self.preferences.gesture_haptics;
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.toggle_natural_scroll {
                    self.preferences.trackpad_natural_scroll =
                        !self.preferences.trackpad_natural_scroll;
                    self.save_preferences();
                    self.chrome.hold();
                }
                if let Some(sens) = action.trackpad_sensitivity {
                    self.preferences.trackpad_sensitivity =
                        crate::prefs::clean_trackpad_sensitivity(sens);
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.consumed_latch {
                    self.latched.clear();
                    self.chrome.hold();
                }
                if let Some(choice) = action.orientation_choice {
                    self.set_orientation_choice(choice);
                    self.chrome.hold();
                    ui.ctx().request_repaint();
                }
                if let Some(tap) = action.capsule_tap {
                    match tap {
                        crate::lifecycle_core::CapsuleTapAction::SuspendControl => {
                            self.release_control_session();
                        }
                        crate::lifecycle_core::CapsuleTapAction::RequestControl
                        | crate::lifecycle_core::CapsuleTapAction::RetryRequest => {
                            let _ = self.request_control_session();
                        }
                        crate::lifecycle_core::CapsuleTapAction::None => {}
                    }
                    self.chrome.hold();
                    ui.ctx().request_repaint();
                }

                let target = self.viewer.viewport.full_rect(area, self.video_size);
                if clipboard_card_open {
                    self.chrome.hold();
                }
                let screen_id = self.current_viewed_screen().unwrap_or(0);
                if let Some(track_index) =
                    self.videos.as_ref().and_then(|v| v.current_track_index())
                    && let Some(transport) = self.transport.as_ref()
                {
                    transport.set_track_index(track_index);
                }
                if let Some(pip_texture) = self.pip_texture.as_ref()
                    && self.pip_size.x > 0.0
                    && self.pip_size.y > 0.0
                {
                    let max_w = (area.width() * 0.3).clamp(120.0, 360.0);
                    let pip_w = max_w.min(area.width() * 0.5);
                    let pip_h =
                        (pip_w * self.pip_size.y / self.pip_size.x).min(area.height() * 0.4);
                    let pip_rect = egui::Rect::from_min_size(
                        egui::pos2(area.right() - pip_w - 12.0, area.top() + 64.0),
                        egui::vec2(pip_w, pip_h),
                    );
                    if pip_rect.width() > 10.0 && pip_rect.height() > 10.0 {
                        ui.painter()
                            .rect_filled(pip_rect.expand(3.0), 6.0, egui::Color32::BLACK);
                        ui.painter().image(
                            pip_texture.id(),
                            pip_rect,
                            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                        ui.painter().rect_stroke(
                            pip_rect,
                            4.0,
                            egui::Stroke::new(1.0, pal().accent_light),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                let effects = self.picture_effects();
                if effects.crosshair
                    || effects.grid
                    || (ast.as_ref().is_some_and(|s| s.enabled) && !drawing_overlay)
                {
                    let tool_for_paint = self.annotation.clone();
                    let draw_ink = ast.as_ref().is_some_and(|s| s.enabled) && !drawing_overlay;
                    let _ = egui::Area::new(egui::Id::new("yonder-picture-overlays"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(target.min)
                        .constrain(false)
                        .movable(false)
                        .interactable(false)
                        .show(ui.ctx(), |ui| {
                            ui.allocate_exact_size(target.size(), egui::Sense::hover());
                            ui.shrink_clip_rect(area);
                            if draw_ink && let Some(tool) = tool_for_paint.as_ref() {
                                crate::annotation_ui::paint_strokes(ui, target, tool, screen_id);
                            }
                            effects.paint_overlays(ui.painter(), target);
                        });
                }

                let mut exit_draw = false;
                if drawing_overlay {
                    if let Some(tool) = self.annotation.clone() {
                        let _ = egui::Area::new(egui::Id::new("annotation-canvas"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(target.min)
                            .movable(false)
                            .constrain(false)
                            .show(ui.ctx(), |ui| {
                                ui.allocate_exact_size(target.size(), egui::Sense::hover());
                                crate::annotation_ui::paint_strokes(ui, target, &tool, screen_id);
                                crate::annotation_ui::handle_draw_area(
                                    ui, target, &tool, screen_id,
                                );
                            });
                        let bottom_margin = self.overlay_bridge.insets.bottom_chrome_margin(false);
                        let _ = egui::Window::new(
                            crate::i18n::viewer::annotation_t(crate::i18n::lang()).title,
                        )
                        .id(egui::Id::new("yonder-annotation-toolbar"))
                        .order(egui::Order::Foreground)
                        .anchor(
                            egui::Align2::CENTER_BOTTOM,
                            egui::vec2(0.0, -bottom_margin.max(8.0)),
                        )
                        .movable(false)
                        .resizable(false)
                        .collapsible(false)
                        .title_bar(false)
                        .frame(
                            egui::Frame::window(ui.style())
                                .fill(pal().surface)
                                .inner_margin(egui::Margin::symmetric(10, 8)),
                        )
                        .show(ui.ctx(), |ui| {
                            exit_draw = crate::annotation_ui::paint_draw_toolbar(ui, &tool);
                        });
                        self.chrome.hold();
                    }
                }
                if exit_draw {
                    self.exit_annotation();
                }
                if self.annotation_restore_control {
                    let still_transitioning = self
                        .annotation
                        .as_ref()
                        .is_some_and(|t| t.snapshot().enabled || t.snapshot().toggling);
                    if !still_transitioning {
                        if self.screen == crate::Screen::Viewer
                            && !self.annotation_open
                            && self.session_mode == crate::SessionMode::Control
                            && let Some(control) = token.as_ref()
                        {
                            let _ = control.take();
                        }
                        self.annotation_restore_control = false;
                    }
                }
                // A tap on the picture shows the controls, or puts them away
                // again: the HUD hides itself after a few seconds, and this is
                // how the user beats it to it.
                if tapped {
                    self.chrome.toggle();
                }
                if action.interacting || self.editor.is_some() {
                    self.chrome.hold();
                }
                if action.back {
                    let ctx = ui.ctx().clone();
                    self.perform_back(&ctx);
                    return;
                }
                if action.leave_session || action.close {
                    let ctx = ui.ctx().clone();
                    self.request_leave_session(crate::back::LeaveTarget::Device, &ctx);
                    return;
                }
                if action.reconnect {
                    let mode = self.session_mode;
                    self.start_connect(mode);
                    return;
                }
                if action.settings {
                    if self.annotation_open {
                        self.exit_annotation();
                    }
                    self.stop_input();
                    self.settings_subpage = None;
                    self.screen = crate::Screen::ViewingSettings;
                    return;
                }
                if action.audio {
                    self.stop_input();
                    self.screen = crate::Screen::Audio;
                    return;
                }
                if action.screens {
                    self.stop_input();
                    self.screens_focus_camera = false;
                    self.screen = crate::Screen::Screens;
                    return;
                }
                if action.cameras {
                    self.stop_input();
                    self.screens_focus_camera = true;
                    self.screen = crate::Screen::Screens;
                    return;
                }
                if action.display_tools {
                    self.stop_input();
                    self.screen = crate::Screen::DisplayTools;
                    return;
                }
                if action.transfer_badge_tap {
                    self.open_files_tasks_tab();
                    return;
                }
                if action.files {
                    self.stop_input();
                    self.files_return = crate::Screen::Viewer;
                    self.screen = crate::Screen::Files;
                    return;
                }
                if action.annotate {
                    if self.annotation.is_none() {
                        self.annotation = self
                            .stream_handle()
                            .map(crate::annotation::AnnotationTool::new);
                    }
                    if let Some(tool) = self.annotation.clone() {
                        if !tool.snapshot().supported {
                            self.push_action_failure(
                                "annotate",
                                crate::notices::NoticeLevel::Warning,
                                crate::notices::NoticeCode::AnnotateFailed,
                                "annotation unsupported or not negotiated",
                                None,
                            );
                        } else {
                            self.stop_input();
                            match tool.set_enabled(true) {
                                Ok(()) => {
                                    self.annotation_open = true;
                                    self.annotation_restore_control = false;
                                    ui.ctx().request_repaint();
                                }
                                Err(e) => {
                                    self.push_action_failure(
                                        "annotate",
                                        crate::notices::NoticeLevel::Warning,
                                        crate::notices::NoticeCode::AnnotateFailed,
                                        e,
                                        None,
                                    );
                                    self.annotation_open = false;
                                }
                            }
                        }
                    }
                    self.chrome.hold();
                }
                if let Some(style) = action.typing {
                    self.stop_input();
                    self.typing.clear();
                    if let Some(control) = token.as_ref() {
                        control.clear_keyboard_queue();
                    }
                    self.preferences.direct_typing = style.code();
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.keyboard {
                    let holding = token
                        .as_ref()
                        .is_some_and(|c| c.state() == crate::control::State::Holding);
                    match keyboard_toggle_target(self.editor.is_some(), holding) {
                        KeyboardToggle::Close => self.close_remote_keyboard(ui.ctx()),
                        KeyboardToggle::Open => self.open_remote_keyboard(ui.ctx()),
                        KeyboardToggle::Ignore => {}
                    }
                }
                if action.toggle_mode {
                    self.stop_input();
                    let mode = self.gesture.mode().other();
                    let released = self.gesture.set_mode(mode);
                    let mut released = released;
                    released.extend(self.trackpad.release());
                    if !released.is_empty()
                        && let Some(control) = token.as_ref()
                    {
                        control.release_remote_inputs(&released);
                    }
                    if mode == ui::gesture::Mode::Trackpad {
                        self.request_touch_params_refresh();
                        if let Some(control) = token.as_ref()
                            && let Some((x, y)) = control.remote_cursor_unit()
                        {
                            self.trackpad.set_cursor(egui::pos2(x, y));
                        }
                    }
                    self.preferences.trackpad = mode.code();
                    self.save_preferences();
                    self.chrome.hold();
                }
                if let Some(modifier) = action.toggle_modifier {
                    self.latched.toggle(modifier);
                    self.chrome.hold();
                }
                if let Some(usage) = action.key
                    && let Some(control) = self.control.clone()
                {
                    control.tap_key(usage, &self.latched.take());
                    self.chrome.hold();
                }
                if action.quality.is_some()
                    && let Some(transport) = self.transport.clone()
                {
                    let mut stream = self.stream_for_open_device();
                    if let Some(tier) = action.quality {
                        stream.quality = tier_of(tier);
                        stream.bitrate_kbps = 0;
                    }
                    self.apply_stream(&transport, stream);
                }
            });
    }

    pub(crate) fn stop_input(&mut self) {
        self.editor = None;
        self.release_remote_inputs();
    }

    /// Drive remote keyboard input through one serial FIFO.
    ///
    /// Java editor messages are always drained into the bounded FIFO first —
    /// never paused for an in-flight paste — and then the queue is advanced at
    /// the current clock. Coalesce drafts are flushed into the FIFO *before* a
    /// following key so remote order stays text -> Backspace -> Enter; closing
    /// or cancelling clears Coalesce without sending.
    fn poll_editor(&mut self, ctx: &egui::Context, control: &crate::control::ControlChannel) {
        use crate::ime::Chunk;
        let now = std::time::Instant::now();

        // Overlay input gate never leaks keys or drafts. Do not close the
        // editor merely because egui `i.focused` is false: an Android Dialog
        // window owns focus while the main Activity window may report unfocused.
        if control.input_blocked() {
            self.typing.clear();
            control.clear_keyboard_queue();
            self.editor = None;
            return;
        }
        // Real window focus loss also clears Coalesce (FIFO release already ran
        // through `release_remote_inputs` on this same event).
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(false))) {
            self.typing.clear();
            control.clear_keyboard_queue();
        }

        let direct =
            ui::panels::Typing::of(self.preferences.direct_typing) == ui::panels::Typing::Direct;
        let mut queued = Vec::new();
        if let Some(editor) = self.editor.as_ref() {
            while queued.len() < 256 && !control.keyboard_queue_full() {
                match editor.poll() {
                    Some(message) => queued.push(message),
                    None => break,
                }
            }
        }

        let mut closed = false;
        for message in queued {
            if let Some(pm) = message.strip_prefix("pmode:") {
                self.remote_password_mode = pm.trim() == "1";
                continue;
            }
            match crate::ime::chunk(&message) {
                Chunk::Closed => {
                    closed = true;
                    break;
                }
                Chunk::Backspace => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::BACKSPACE);
                }
                Chunk::ForwardDelete => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::DELETE);
                }
                Chunk::Enter => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::ENTER);
                }
                Chunk::KpEnter => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::key(0x58));
                }
                Chunk::Escape => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::ESCAPE);
                }
                Chunk::Text(text) => {
                    if direct {
                        if let Some(ready) = self.typing.push(&text, now) {
                            self.send_typing(control, &ready);
                        }
                    } else {
                        self.send_typing(control, &text);
                    }
                }
                Chunk::Segment { seq, text } => {
                    self.last_retry_text = Some(text.clone());
                    match control.enqueue_segment_text(seq, &text) {
                        Ok(()) => {
                            if let Some(notice) = control.keyboard_notice() {
                                self.push_action_failure(
                                    "input-send",
                                    crate::notices::NoticeLevel::Warning,
                                    crate::notices::NoticeCode::InputSendFailed,
                                    notice,
                                    None,
                                );
                            }
                        }
                        Err(error) => self.push_action_failure(
                            "input-send",
                            crate::notices::NoticeLevel::Warning,
                            crate::notices::NoticeCode::InputSendFailed,
                            error.text(),
                            None,
                        ),
                    }
                }
                Chunk::Physical { code, down, repeat } => {
                    if let Some(usage) = crate::keyboard::physical(code) {
                        if let Err(error) = control.enqueue_remote_key(usage, down, repeat) {
                            self.push_action_failure(
                                "input-send",
                                crate::notices::NoticeLevel::Warning,
                                crate::notices::NoticeCode::InputSendFailed,
                                error.text(),
                                None,
                            );
                        }
                    }
                }
                Chunk::Ignore => {}
            }
        }

        if closed {
            // Direct close/cancel drops Coalesce and queued Direct keys so old
            // Chinese text never pastes after dismissing. Segment close keeps
            // already-confirmed explicit `send` items in the FIFO to drain.
            self.typing.clear();
            self.editor = None;
            self.chrome.show();
            if direct {
                control.clear_keyboard_queue();
                return;
            }
        } else if self.editor.is_some() {
            if let Some(ready) = self.typing.due(now) {
                self.send_typing(control, &ready);
            }
        } else {
            self.typing.clear();
        }

        control.advance_keyboard_queue_at(now);
        if let Some(notice) = control.keyboard_notice() {
            self.push_action_failure(
                "input-send",
                crate::notices::NoticeLevel::Warning,
                crate::notices::NoticeCode::InputSendFailed,
                notice,
                None,
            );
        }

        // Event-driven repaint: only exact FIFO/paste deadlines or Coalesce
        // remaining time (never a fixed 60ms/25ms idle loop). New Java messages
        // wake Rust immediately through `nativeEditorWake`.
        let mut next = control.next_keyboard_delay(now);
        if let Some(remaining) = self.typing.remaining(now) {
            next = Some(next.map_or(remaining, |n| n.min(remaining)));
        }
        if let Some(delay) = next {
            ctx.request_repaint_after(delay);
        }
        if let Some(editor) = self.editor.as_ref() {
            editor.update_status(&self.remote_keyboard_status_text(control, true));
        }
    }

    /// Full remote keyboard status string: mode (direct / segment / password),
    /// clipboard permission, clipboard-overwrite warning, queue & failure text.
    pub(crate) fn remote_keyboard_status_text(
        &self,
        control: &crate::control::ControlChannel,
        compact_for_java: bool,
    ) -> String {
        let en = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        );
        let direct =
            ui::panels::Typing::of(self.preferences.direct_typing) == ui::panels::Typing::Direct;
        let mut parts: Vec<String> = Vec::new();
        if !compact_for_java {
            if direct {
                parts.push(
                    if en {
                        "Direct"
                    } else {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).direct_mode_label
                    }
                    .to_owned(),
                );
            } else if self.remote_password_mode {
                parts.push(
                    if en {
                        "Segment · Password"
                    } else {
                        crate::i18n::settings::settings_t(crate::i18n::lang())
                            .segment_password_mode_label
                    }
                    .to_owned(),
                );
            } else {
                parts.push(
                    if en {
                        "Segment"
                    } else {
                        crate::i18n::settings::settings_t(crate::i18n::lang()).segment_mode_label
                    }
                    .to_owned(),
                );
            }
            parts.push(if control.can_paste() {
                if en {
                    "Clipboard sync on"
                } else {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).clipboard_perm_available
                }
                .to_owned()
            } else {
                if en {
                    "No clipboard perm: ASCII keys only".to_owned()
                } else {
                    crate::i18n::settings::settings_t(crate::i18n::lang())
                        .no_clipboard_perm_ascii
                        .to_owned()
                }
            });
        } else if !direct && self.remote_password_mode {
            parts.push(
                if en {
                    "Password mode"
                } else {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).password_mode_short
                }
                .to_owned(),
            );
        }
        parts.push(if en {
            "Pasting overwrites remote clipboard".to_owned()
        } else {
            crate::i18n::settings::settings_t(crate::i18n::lang())
                .paste_overwrites_clipboard
                .to_owned()
        });
        let ks = control.keyboard_status_text();
        if !ks.is_empty() {
            parts.push(ks);
        }
        parts.join(" · ")
    }

    /// Flush Coalesce into the FIFO *before* a key tap (never on dismissal).
    fn flush_typing(&mut self, control: &crate::control::ControlChannel) {
        if let Some(ready) = self.typing.take() {
            self.send_typing(control, &ready);
        }
    }

    fn send_typing(&mut self, control: &crate::control::ControlChannel, text: &str) {
        match control.submit(text) {
            Ok(()) => {
                if !text.is_empty() {
                    self.last_retry_text = Some(text.to_owned());
                }
                if control.keyboard_notice().is_none() {
                    self.notices.dismiss_key("input-send");
                }
            }
            Err(error) => {
                self.last_retry_text = Some(text.to_owned());
                self.push_action_failure(
                    "input-send",
                    crate::notices::NoticeLevel::Warning,
                    crate::notices::NoticeCode::InputSendFailed,
                    error,
                    None,
                );
            }
        }
    }

    /// One editor key (Backspace / Forward Delete / Enter / KP Enter / Esc),
    /// serialized in the FIFO behind any text committed before it.
    fn type_editor_key(&mut self, control: &crate::control::ControlChannel, usage: u32) {
        match control.enqueue_tap(usage, &[]) {
            Ok(()) => {}
            Err(error) => self.push_action_failure(
                "input-send",
                crate::notices::NoticeLevel::Warning,
                crate::notices::NoticeCode::InputSendFailed,
                error.text(),
                None,
            ),
        }
    }

    /// Send `stream` to the running session and remember it for this device.
    pub(crate) fn apply_stream(
        &mut self,
        transport: &std::sync::Arc<crate::net::TransportChannel>,
        stream: StreamSettings,
    ) {
        let stream = self.preferences.clean_stream(stream);
        if !transport.request(stream) {
            log::warn!(
                "the session has no transport channel; keeping the setting for the next connect"
            );
        }
        if let Some(device_id) = self.open.clone() {
            self.preferences.set_stream_for(&device_id, stream);
            self.save_preferences();
        }
    }

    pub(crate) fn settings_screen(&mut self, ui: &mut egui::Ui) {
        ui.ctx().data_mut(|data| {
            data.insert_temp(crate::ui::settings::rate_draft_open_id(), false);
        });
        self.pending_link = None;
        let device = self
            .open_device()
            .map(|device| device.alias)
            .unwrap_or_else(|| {
                crate::i18n::settings::settings_t(crate::i18n::lang())
                    .this_device_fallback
                    .to_owned()
            });
        let Some(device_id) = self.open.clone() else {
            self.screen = crate::Screen::Devices;
            return;
        };
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let stream = self.preferences.stream_for(&device_id);
                let mut model = model_of(stream);
                let mut extra = crate::settings_extra::ExtraSettings::from_preferences(
                    &self.preferences,
                    stream,
                );
                let extra_ctx = crate::settings_extra::ExtraContext {
                    in_session: self.transport.is_some(),
                    all_files_access: crate::file_saf::is_all_files_access(),
                };
                let mut cinema_draft = stream.cinema;
                let mut background_audio_draft = self.preferences.background_audio;
                let state = self.transport.as_ref().and_then(|t| t.state());
                let effective = state
                    .as_ref()
                    .and_then(|state| state.effective_quality())
                    .map(tier_view)
                    .filter(|tier| *tier != Tier::Auto);
                let effective_fps = state.as_ref().and_then(|state| state.effective_fps());
                let error = self
                    .transport
                    .as_ref()
                    .map(|transport| transport.error())
                    .unwrap_or_default();
                let link =
                    crate::deeplink::format(&device_id, self.preferences.stream_for(&device_id));
                if self.last_copied_link != link {
                    self.copy_note.clear();
                    self.last_copied_link.clear();
                }

                let subpage = self.settings_subpage;
                let title = subpage.map(|s| s.title()).unwrap_or(crate::i18n::devices::devices_t(crate::i18n::lang()).watch_settings);
                let header_action = ui::settings::header(ui, title);
                let mut copy_link = false;
                let mut open_weak = false;
                let mut pick_lossless = false;
                let mut clear_lossless = false;
                let mut subpage_done = false;
                let mut ex_act = crate::settings_extra::ExtraSettingsAction::default();

                if let Some(sub) = subpage {
                    let sub_id: u8 = match sub {
                        crate::ui::settings::Subpage::Codec => 0,
                        crate::ui::settings::Subpage::WeakNetwork => 1,
                    };
                    ui::controls::page_scroll(("settings-subpage", sub_id)).show(ui, |ui| {
                        match sub {
                            crate::ui::settings::Subpage::Codec => {
                                let options: [(Option<farwing_protocol::session::Codec>, &str, &str); 4] = [
                                    (None, crate::i18n::settings::settings_t(crate::i18n::lang()).auto, crate::i18n::settings::settings_t(crate::i18n::lang()).codec_host_picks),
                                    (Some(farwing_protocol::session::Codec::H264), crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h264, crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h264_note),
                                    (Some(farwing_protocol::session::Codec::Hevc), crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h265, crate::i18n::settings::settings_t(crate::i18n::lang()).codec_h265_note),
                                    (Some(farwing_protocol::session::Codec::Av1), crate::i18n::settings::settings_t(crate::i18n::lang()).codec_av1, crate::i18n::settings::settings_t(crate::i18n::lang()).codec_av1_note),
                                ];
                                ui::controls::card().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for (i, (value, label, detail)) in options.iter().enumerate() {
                                        if i > 0 {
                                            ui::settings::row_separator(ui);
                                        }
                                        if ui::settings::menu_row(
                                            ui,
                                            label,
                                            detail,
                                            Some(extra.codec == *value),
                                            true,
                                            false,
                                        ).clicked() {
                                            extra.codec = *value;
                                            subpage_done = true;
                                        }
                                    }
                                });
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(crate::i18n::settings::settings_t(crate::i18n::lang()).codec_auto_note_long)
                                        .size(ui::theme::SMALL)
                                        .color(pal().muted),
                                );
                            }
                            crate::ui::settings::Subpage::WeakNetwork => {
                                let options = [
                                    (ui::transport::Weak::Bitrate, crate::i18n::settings::settings_t(crate::i18n::lang()).weak_fps_first),
                                    (ui::transport::Weak::FrameRate, crate::i18n::settings::settings_t(crate::i18n::lang()).weak_quality_first),
                                ];
                                ui::controls::card().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    for (i, (value, detail)) in options.iter().enumerate() {
                                        if i > 0 {
                                            ui::settings::row_separator(ui);
                                        }
                                        if ui::settings::menu_row(
                                            ui,
                                            value.label(),
                                            detail,
                                            Some(model.weak == *value),
                                            true,
                                            false,
                                        ).clicked() {
                                            model.weak = *value;
                                            subpage_done = true;
                                        }
                                    }
                                });
                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(crate::i18n::settings::settings_t(crate::i18n::lang()).weak_strategy_note_long)
                                        .size(ui::theme::SMALL)
                                        .color(pal().muted),
                                );
                            }
                        }
                    });
                    if subpage_done {
                        self.settings_subpage = None;
                    }
                } else {
                    let mut category = self.settings_category;
                    if ui::settings::category_bar(ui, &mut category) {
                        self.settings_category = category;
                    }
                    ui::controls::page_scroll((
                        "viewing-settings",
                        self.settings_category.label(),
                    ))
                    .show(ui, |ui| {
                        match self.settings_category {
                            crate::ui::settings::Category::Quality => {
                                let act = ui::settings::body(
                                    ui,
                                    &mut model,
                                    &ui::settings::Context {
                                        device: &device,
                                        effective,
                                        effective_fps,
                                        max_mbps: crate::prefs::MAX_CUSTOM_MBPS,
                                        error: error.clone(),
                                        link: link.clone(),
                                        copy_note: self.copy_note.clone(),
                                        lossless_available: self.preferences.lossless444,
                                        lossless_active: stream.quality == Quality::Lossless,
                                    },
                                );
                                copy_link = act.copy_link;
                                open_weak = act.open_weak;
                                pick_lossless = act.pick_lossless;
                                clear_lossless = act.clear_lossless;
                            }
                            crate::ui::settings::Category::Codec => {
                                ex_act = crate::settings_extra::show_codec_category(
                                    ui,
                                    &mut extra,
                                    &extra_ctx,
                                );
                            }
                            crate::ui::settings::Category::Sound => {
                                ex_act = crate::settings_extra::show_sound_category(
                                    ui,
                                    &mut extra,
                                    &extra_ctx,
                                );
                                ui::controls::section(ui, crate::i18n::settings::settings_t(crate::i18n::lang()).av_sync_label, "", |ui| {
                                    ui::settings::switch_row(
                                        ui,
                                        crate::i18n::settings::settings_t(crate::i18n::lang()).cinema_mode_label,
                                        crate::i18n::settings::settings_t(crate::i18n::lang()).cinema_mode_note,
                                        &mut cinema_draft,
                                        true,
                                    );
                                });
                                ui::controls::section(ui, crate::i18n::settings::settings_t(crate::i18n::lang()).background_audio_label, "", |ui| {
                                    let en = crate::native_fields::lang_en(ui.ctx());
                                    ui::settings::switch_row(
                                        ui,
                                        if en { "Background audio" } else { crate::i18n::settings::settings_t(crate::i18n::lang()).background_audio_keep },
                                        if en {
                                            "Off pauses remote sound and releases audio focus in background; resumes on return"
                                        } else {
                                            crate::i18n::settings::settings_t(crate::i18n::lang()).background_audio_note_long
                                        },
                                        &mut background_audio_draft,
                                        true,
                                    );
                                });
                            }
                            crate::ui::settings::Category::Extra => {
                                ex_act = crate::settings_extra::show_extra_category(
                                    ui,
                                    &mut extra,
                                    &extra_ctx,
                                );

                            }
                        }
                    });
                }

                if open_weak {
                    self.settings_subpage = Some(crate::ui::settings::Subpage::WeakNetwork);
                }
                if ex_act.open_codec {
                    self.settings_subpage = Some(crate::ui::settings::Subpage::Codec);
                }
                if pick_lossless {
                    extra.lossless444 = true;
                    extra.quality_lossless = true;
                    extra.chroma444 = true;
                }
                if clear_lossless {
                    extra.quality_lossless = false;
                }

                // Pre-commit valid open numeric drafts into `model` before `merged`
                // (and before link generation below) so a link copy carries the
                // user's latest typed rate, and Back force-commit flushes text.
                let wants_draft_commit = copy_link
                    || ui.ctx().data(|d| {
                        d.get_temp::<bool>(crate::ui::settings::force_commit_draft_id())
                            .unwrap_or(false)
                    });
                if wants_draft_commit {
                    self.overlay_bridge.pull_drafts_only(ui.ctx());
                    for spec in crate::native_fields::rate_draft_specs(ui.ctx()) {
                        let draft = ui.ctx().data(|d| d.get_temp::<String>(spec.draft_id));
                        if let Some(text) = draft
                            && let Ok(n) = text.trim().parse::<u32>()
                            && n >= spec.min
                            && n <= spec.max
                        {
                            if spec.unit.contains("Mbps") {
                                model.mbps = n;
                            } else if spec.unit.contains("FPS") {
                                model.fps = n;
                            }
                            ui.data_mut(|d| d.remove_temp::<String>(spec.draft_id));
                            crate::native_fields::set_native_draft_open(ui.ctx(), &spec.key, false);
                            crate::native_fields::set_rate_draft_spec(ui.ctx(), None, &spec.key);
                            ui.ctx().memory_mut(|m| m.surrender_focus(spec.draft_id));
                            crate::native_fields::request_hide_ime(ui.ctx());
                        }
                    }
                }

                // One value-diff merge for base model + extra draft: apply, save and
                // push live in a single pass.
                {
                    let mut next_prefs = self.preferences.clone();
                    let mut merged = stream;
                    merged.quality = tier_of(model.tier);
                    merged.bitrate_kbps = if model.tier == Tier::Custom {
                        model.mbps.max(1) * 1_000
                    } else {
                        0
                    };
                    merged.fps = model.fps;
                    merged.weak_network = match model.weak {
                        ui::transport::Weak::Bitrate => {
                            farwing_protocol::session::WeakNetwork::Bitrate
                        }
                        ui::transport::Weak::FrameRate => {
                            farwing_protocol::session::WeakNetwork::FrameRate
                        }
                    };
                    extra.apply_to(&mut next_prefs, &mut merged);
                    if let Some(choice) = ex_act.theme {
                        next_prefs.set_theme_choice(choice);
                    }
                    if let Some(lang_val) = ex_act.language {
                        next_prefs.set_language_choice(lang_val);
                    }
                    merged.cinema = cinema_draft;
                    next_prefs.background_audio = background_audio_draft;
                    merged = next_prefs.clean_stream(merged);

                    let stream_changed = merged.quality != stream.quality
                        || merged.bitrate_kbps != stream.bitrate_kbps
                        || merged.fps != stream.fps
                        || merged.weak_network != stream.weak_network
                        || merged.hdr != stream.hdr
                        || merged.chroma444 != stream.chroma444;
                    let codec_changed = merged.codec != stream.codec;
                    let cinema_changed = merged.cinema != stream.cinema;
                    let caps_pref_changed = next_prefs.ten_bit != self.preferences.ten_bit
                        || next_prefs.lossless444 != self.preferences.lossless444;
                    let audio_changed = next_prefs.audio_volume != self.preferences.audio_volume
                        || next_prefs.audio_muted != self.preferences.audio_muted;
                    let clipboard_changed = next_prefs.clipboard_sync != self.preferences.clipboard_sync
                        || next_prefs.clipboard_files != self.preferences.clipboard_files;
                    let anything = stream_changed
                        || codec_changed
                        || cinema_changed
                        || caps_pref_changed
                        || audio_changed
                        || clipboard_changed
                        || next_prefs.storage_all != self.preferences.storage_all
                        || next_prefs.sharpen != self.preferences.sharpen
                        || next_prefs.color_filter != self.preferences.color_filter
                        || next_prefs.crosshair != self.preferences.crosshair
                        || next_prefs.grid != self.preferences.grid
                        || next_prefs.trackpad_sensitivity != self.preferences.trackpad_sensitivity
                        || next_prefs.trackpad_accel != self.preferences.trackpad_accel
                        || next_prefs.trackpad_natural_scroll != self.preferences.trackpad_natural_scroll
                        || next_prefs.secure_keyboard_compat
                            != self.preferences.secure_keyboard_compat
                        || next_prefs.background_audio != self.preferences.background_audio
                        || next_prefs.gesture_haptics != self.preferences.gesture_haptics
                        || next_prefs.theme != self.preferences.theme
                        || next_prefs.language != self.preferences.language
                        || next_prefs.allow_remote_touch_with_a11y
                            != self.preferences.allow_remote_touch_with_a11y;

                    if audio_changed {
                        self.audio.set_volume(next_prefs.audio_volume);
                        self.audio.set_muted(next_prefs.audio_muted);
                    }
                    if cinema_changed {
                        self.audio.set_cinema(cinema_draft);
                    }
                    if clipboard_changed {
                        if let Some(cb) = crate::net::clipboard() {
                            cb.set_sync_enabled(next_prefs.clipboard_sync);
                            cb.set_files_enabled(next_prefs.clipboard_files);
                        }
                    }
                    if anything {
                        self.preferences = next_prefs;
                        self.preferences.set_stream_for(&device_id, merged);
                        self.save_preferences();
                        if stream_changed || codec_changed {
                            self.copy_note.clear();
                            self.last_copied_link.clear();
                        }
                        let live = self.transport.is_some() && (self.video.is_some() || self.connecting);
                        if live && (codec_changed || caps_pref_changed) {
                            let mode = self.session_mode;
                            self.start_connect(mode);
                            return;
                        }
                        if live
                            && (stream_changed || cinema_changed)
                            && let Some(transport) = self.transport.clone()
                        {
                            self.apply_stream(&transport, merged);
                        }
                    }
                }

                ui.ctx().data_mut(|data| {
                    data.insert_temp(crate::ui::settings::force_commit_draft_id(), false);
                });
                if ex_act.open_all_files_settings {
                    self.request_all_files_access();
                }
                if ex_act.pull_clipboard {
                    self.pull_clipboard_now();
                }
                if copy_link {
                    let link = crate::deeplink::format(
                        &device_id,
                        self.preferences.stream_for(&device_id),
                    );
                    // System clipboard is the ONLY clipboard channel (never egui
                    // `copy_text` / process-local fake clipboard). When system
                    // write fails, show full selectable fallback text instead.
                    match crate::intent::copy_link_feedback(&link) {
                        crate::intent::CopyLinkFeedback::CopiedToSystem => {
                            self.selectable_link_fallback = None;
                            self.copy_note = crate::i18n::sysmsg::sys_t(crate::i18n::lang()).link_copied.to_owned();
                        }
                        crate::intent::CopyLinkFeedback::ShowSelectableFallback(full) => {
                            self.selectable_link_fallback = Some(full);
                            self.copy_note =
                                crate::i18n::settings::settings_t(crate::i18n::lang()).link_copied_fallback_note.to_owned();
                        }
                    }
                    self.last_copied_link = link;
                }
                if header_action.back {
                    self.perform_back(ui.ctx());
                }
            });
    }

    fn sub_page_back(&mut self, ctx: &egui::Context) {
        self.perform_back(ctx);
    }

    pub(crate) fn audio_screen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let back = ui::settings::header(
                    ui,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).audio_and_mic_title,
                )
                .back;
                ui::controls::page_scroll("audio-controls").show(ui, |ui| {
                    crate::ui::controls::card().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.render_audio_controls(ui);
                    });
                });
                if back {
                    self.sub_page_back(ui.ctx());
                }
            });
    }

    pub(crate) fn screens_screen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let back = ui::settings::header(
                    ui,
                    crate::i18n::settings::settings_t(crate::i18n::lang()).screens_and_camera_title,
                )
                .back;
                let Some(handle) = self.stream_handle() else {
                    ui.label(
                        crate::i18n::settings::settings_t(crate::i18n::lang()).no_active_session,
                    );
                    if back {
                        self.sub_page_back(ui.ctx());
                    }
                    return;
                };
                let current = self.current_viewed_screen();
                let pip = self
                    .videos
                    .as_ref()
                    .and_then(|v| v.pip_screen())
                    .or(self.pip_screen);
                let focus_camera = self.screens_focus_camera;
                let mut picker_action = None;
                let mut camera_action = None;
                let display_ui = &mut self.display_ui;
                ui::controls::page_scroll("screens-picker").show(ui, |ui| {
                    let mut picker =
                        |ui: &mut egui::Ui, display_ui: &mut crate::display_ui::DisplayUiState| {
                            if let Some(a) = crate::display_ui::show_screen_picker(
                                ui, &handle, display_ui, current, pip,
                            ) {
                                picker_action = Some(a);
                            }
                        };
                    let mut cameras =
                        |ui: &mut egui::Ui, display_ui: &mut crate::display_ui::DisplayUiState| {
                            ui.add_space(8.0);
                            if let Some(a) =
                                crate::display_ui::show_camera_controls(ui, &handle, display_ui)
                            {
                                camera_action = Some(a);
                            }
                        };
                    if focus_camera {
                        cameras(ui, display_ui);
                        picker(ui, display_ui);
                    } else {
                        picker(ui, display_ui);
                        cameras(ui, display_ui);
                    }
                });
                if back {
                    self.sub_page_back(ui.ctx());
                    return;
                }
                match picker_action {
                    Some(crate::display_ui::ScreenPickerAction::WatchScreen {
                        screen_id,
                        pip: false,
                    }) => {
                        self.switch_main_screen(screen_id);
                        self.sub_page_back(ui.ctx());
                    }
                    Some(crate::display_ui::ScreenPickerAction::WatchScreen {
                        screen_id,
                        pip: true,
                    }) => {
                        self.set_pip_screen(Some(screen_id));
                        self.sub_page_back(ui.ctx());
                    }
                    Some(crate::display_ui::ScreenPickerAction::TogglePipScreen(_)) => {
                        self.set_pip_screen(None);
                    }
                    Some(crate::display_ui::ScreenPickerAction::StopScreen(screen_id)) => {
                        if let Some(h) = self.stream_handle() {
                            crate::runtime().spawn(async move {
                                let _ = h.set_screen_capture(screen_id, false).await;
                            });
                        }
                        if self.pip_screen == Some(screen_id) {
                            self.set_pip_screen(None);
                        }
                    }
                    Some(crate::display_ui::ScreenPickerAction::OpenCamera { camera_id }) => {
                        self.open_camera_view(camera_id);
                        self.sub_page_back(ui.ctx());
                    }
                    None => {}
                }
                match camera_action {
                    Some(crate::display_ui::CameraAction::Open(id)) => {
                        self.open_camera_view(id);
                        self.sub_page_back(ui.ctx());
                    }
                    Some(crate::display_ui::CameraAction::SetParams { id, params }) => {
                        if let Err(e) = handle.set_camera_params(id, params) {
                            self.display_ui.notice = format!("{e:#}");
                        }
                    }
                    Some(crate::display_ui::CameraAction::Adjust {
                        id,
                        control,
                        value,
                        auto,
                    }) => {
                        if let Err(e) = handle.adjust_camera(id, control, value, auto) {
                            self.display_ui.notice = format!("{e:#}");
                        }
                    }
                    None => {}
                }
            });
    }

    pub(crate) fn display_tools_screen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let back = ui::settings::header(
                    ui,
                    crate::i18n::settings::settings_t(crate::i18n::lang())
                        .display_and_topology_title,
                )
                .back;
                let Some(handle) = self.stream_handle() else {
                    ui.label(
                        crate::i18n::settings::settings_t(crate::i18n::lang()).no_active_session,
                    );
                    if back {
                        self.sub_page_back(ui.ctx());
                    }
                    return;
                };
                let mut action = None;
                let display_ui = &mut self.display_ui;
                ui::controls::page_scroll("display-tools").show(ui, |ui| {
                    action = crate::display_ui::show_display_settings(ui, &handle, display_ui);
                });
                if let Some(action) = action
                    && let Err(error) = crate::display_tools::apply_display_action(&handle, &action)
                {
                    self.display_ui.notice = error;
                }
                if back {
                    self.sub_page_back(ui.ctx());
                }
            });
    }

    pub(crate) fn files_screen(&mut self, ui: &mut egui::Ui) {
        if self.file_manager.is_none() {
            let Some(wire) = self.transport.as_ref().map(|t| t.file_transfer()) else {
                self.files_page_state.sync_owner(None);
                let ctx = ui.ctx().clone();
                egui::CentralPanel::default()
                    .frame(ui::controls::page_frame_wide(ui.available_width()))
                    .show(ui, |ui| {
                        if ui::settings::header(
                            ui,
                            crate::i18n::files::t(crate::i18n::lang()).page_title,
                        )
                        .back
                        {
                            self.handle_files_back(&ctx);
                        }
                        ui.label(
                            crate::i18n::settings::settings_t(crate::i18n::lang())
                                .files_need_session_note,
                        );
                    });
                return;
            };
            let root = crate::file_saf::default_local_root()
                .or_else(|| self.data_dir.clone())
                .unwrap_or_else(std::env::temp_dir);
            let allow_all = self.preferences.storage_all && crate::file_saf::is_all_files_access();
            let manager = crate::file_transfer::FileManager::new(wire, root, allow_all);
            manager.start();
            self.file_manager = Some(manager);
            self.files_page_state.reset();
        }
        if self.last_all_files_check.elapsed() >= std::time::Duration::from_secs(1) {
            self.all_files_access = crate::file_saf::is_all_files_access();
            self.last_all_files_check = std::time::Instant::now();
        }
        let manager = self
            .file_manager
            .clone()
            .expect("file manager created above");
        let all_files_access = self.all_files_access || crate::file_saf::is_all_files_access();
        let storage_pref = self.preferences.storage_all;
        let owner =
            self.session_device_id
                .clone()
                .map(|device_id| crate::files_page::FilesPageOwner {
                    device_id,
                    generation: self.session_generation,
                });
        let action = egui::CentralPanel::default()
            .frame(ui::controls::page_frame_wide(ui.available_width()))
            .show(ui, |ui| {
                crate::files_page::show(
                    ui,
                    &manager,
                    &mut self.files_page_state,
                    owner,
                    all_files_access,
                    storage_pref,
                )
            })
            .inner;
        if action.start_saf_upload {
            self.start_saf_upload();
        }
        if action.back {
            self.handle_files_back(ui.ctx());
        }
        if action.open_all_files_settings {
            self.request_all_files_access();
        }
        if let Some(pref) = action.storage_pref_changed {
            self.preferences.storage_all = pref;
            manager.set_allow_all_storage(pref && all_files_access);
            self.save_preferences();
        }
    }

    pub(crate) fn handle_files_back(&mut self, ctx: &egui::Context) {
        if self.files_page_state.back_step() {
            self.overlay_bridge.hide_local_keyboard(ctx);
            ctx.request_repaint();
            return;
        }
        if self.files_return == crate::Screen::Viewer && self.video.is_some() {
            self.screen = crate::Screen::Viewer;
            ctx.request_repaint();
        } else {
            self.request_leave_session(crate::back::LeaveTarget::Device, ctx);
        }
    }
}

/// The settings page's view of a saved stream.
pub(crate) fn model_of(stream: StreamSettings) -> Model {
    Model {
        tier: tier_view(stream.quality),
        mbps: (stream.bitrate_kbps / 1_000).max(1),
        fps: stream.fps,
        weak: match stream.weak_network {
            farwing_protocol::session::WeakNetwork::Bitrate => Weak::Bitrate,
            farwing_protocol::session::WeakNetwork::FrameRate => Weak::FrameRate,
        },
    }
}

/// The base stream fields edited by the quality controls; codec, HDR and
/// chroma444 are filled by `ExtraSettings::apply_to`. `fps` 0 means follow screen.
pub(crate) fn stream_of(model: Model) -> StreamSettings {
    StreamSettings {
        quality: tier_of(model.tier),
        bitrate_kbps: if model.tier == Tier::Custom {
            model.mbps * 1_000
        } else {
            0
        },
        fps: model.fps,
        codec: None,
        weak_network: match model.weak {
            Weak::Bitrate => farwing_protocol::session::WeakNetwork::Bitrate,
            Weak::FrameRate => farwing_protocol::session::WeakNetwork::FrameRate,
        },
        ..Default::default()
    }
}

/// A tier as the screens name it, from the protocol's type.
pub(crate) fn tier_view(quality: Quality) -> Tier {
    Tier::of(match quality {
        Quality::Auto => 0,
        Quality::Low => 1,
        Quality::Standard => 2,
        Quality::High => 3,
        Quality::Ultra => 4,
        Quality::Custom => 5,
        // Only an 8-bit 4:2:0 decoder is offered to the host, so a lossless
        // stream is served as 原画 (Ultra) here.
        Quality::Lossless => 4,
    })
}

/// The protocol's tier for a name the screens use.
pub(crate) fn tier_of(tier: Tier) -> Quality {
    match tier {
        Tier::Auto => Quality::Auto,
        Tier::Low => Quality::Low,
        Tier::Standard => Quality::Standard,
        Tier::High => Quality::High,
        Tier::Ultra => Quality::Ultra,
        Tier::Custom => Quality::Custom,
    }
}

/// The transport summary a viewer's control strip shows.
pub(crate) fn transport_summary(state: Option<&crate::session::StreamState>) -> String {
    let Some(state) = state else {
        return crate::i18n::viewer::viewer_t(crate::i18n::lang())
            .negotiating
            .to_owned();
    };
    let quality = state
        .effective_quality()
        .map(|quality| tier_view(quality).label())
        .unwrap_or(crate::i18n::settings::settings_t(crate::i18n::lang()).auto);
    match state.effective_fps() {
        Some(fps) => format!("{quality} · {fps} FPS"),
        None => quality.to_owned(),
    }
}

impl crate::ControllerApp {
    pub(crate) fn open_remote_keyboard(&mut self, ctx: &egui::Context) {
        let token = self.control.clone();
        if let Some(control) = token.as_ref() {
            self.clipboard_dismissed = true;
            self.stop_input();
            // Mutual exclusion: local native EditText loses focus and
            // hides its IME before the remote bar opens its own IME.
            self.overlay_bridge.hide_local_keyboard(ctx);
            self.remote_password_mode = false;
            self.last_retry_text = None;
            self.typing.clear();
            control.clear_keyboard_queue();
            let typing = ui::panels::Typing::of(self.preferences.direct_typing);
            self.editor = crate::editor::Editor::open(
                self.native,
                control.can_paste(),
                typing == ui::panels::Typing::Direct,
            );
            if self.editor.is_none() {
                self.push_action_failure(
                    "editor-open",
                    crate::notices::NoticeLevel::Warning,
                    crate::notices::NoticeCode::EditorOpenFailed,
                    "remote keyboard open failed",
                    None,
                );
            }
            self.chrome.show();
            ctx.request_repaint();
        }
    }

    pub(crate) fn close_remote_keyboard(&mut self, ctx: &egui::Context) {
        self.typing.clear();
        self.stop_input();
        self.chrome.hold();
        ctx.request_repaint();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyboardToggle {
    Open,
    Close,
    Ignore,
}

pub(crate) fn keyboard_toggle_target(editor_open: bool, holding: bool) -> KeyboardToggle {
    if editor_open {
        KeyboardToggle::Close
    } else if holding {
        KeyboardToggle::Open
    } else {
        KeyboardToggle::Ignore
    }
}

#[cfg(test)]
mod w07_keyboard_tests {
    #[test]
    fn keyboard_toggle_target_table() {
        use super::{KeyboardToggle as K, keyboard_toggle_target};
        assert_eq!(keyboard_toggle_target(false, true), K::Open);
        assert_eq!(keyboard_toggle_target(true, true), K::Close);
        assert_eq!(keyboard_toggle_target(false, false), K::Ignore);
        assert_eq!(keyboard_toggle_target(true, false), K::Close);
    }
}
