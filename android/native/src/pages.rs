//! The app's pages: what `ControllerApp` puts on screen for each [`Screen`].
//!
//! Each page is the desktop's counterpart in touch form — the sign-in card, the
//! device list, a device's page, the viewer and the viewing settings — and
//! keeps its fixed header outside its scrolling body, so a long list cannot
//! push the controls off the top of a phone.

use crate::ui::transport::{Model, Tier, Weak};
use eframe::egui;
use farwing_protocol::session::{Quality, StreamSettings};

use crate::prefs;
use crate::session::Picture;
use crate::ui;

impl crate::ControllerApp {
    pub(crate) fn sign_in_screen(&mut self, ui: &mut egui::Ui) {
        let bounds = ui.available_rect_before_wrap();
        ui.painter().rect_filled(bounds, 0.0, ui::theme::BG);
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
                        egui::RichText::new("正在恢复上次的登录…")
                            .size(ui::theme::SMALL)
                            .color(ui::theme::MUTED),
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
                        header = ui::devices::header(
                            ui,
                            self.devices.len(),
                            online,
                            self.refreshing,
                            &self.status,
                        );
                    });
                let mut list = ui::devices::ListAction::default();
                ui::controls::page_scroll("devices").show(ui, |ui| {
                    list = ui::devices::list(ui, &self.devices, online, &self.list_error);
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
                    self.pending_link = None;
                    self.open = None;
                    self.screen = crate::Screen::Devices;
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
                    self.screen = crate::Screen::ViewingSettings;
                }
            });
    }

    /// The viewer: the picture fills the panel, and the controls float over it
    /// so the picture is never pushed under a scrolled page.
    pub(crate) fn viewer_screen(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(ui::theme::BG))
            .show(ui, |ui| {
                let mut action = ui::viewer::ViewerAction::default();
                let transport = self.transport.clone();
                let state = transport.as_ref().and_then(|transport| transport.state());
                let mut error = transport
                    .as_ref()
                    .map(|transport| transport.error())
                    .unwrap_or_default();
                let summary = transport_summary(state.as_ref());
                let limit = state
                    .as_ref()
                    .and_then(|state| state.limits.as_ref())
                    .map(|limits| format!("上限 {}", tier_view(limits.max_quality().session()).label()))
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
                        self.latched.clear();
                    }
                }
                let refusal = token
                    .as_ref()
                    .map(|control| match control.state() {
                        crate::control::State::Refused(why) => why,
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                if !refusal.is_empty() {
                    error = refusal;
                }
                if !self.input_error.is_empty() {
                    error = self.input_error.clone();
                }
                if let Some(reason) = self.connection_notice {
                    error = reason.to_owned();
                }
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
                let cursor = (control.state == ui::viewer::ControlState::Holding
                    && control.mode == ui::gesture::Mode::Trackpad)
                    .then(|| self.gesture.cursor());
                let mut tapped = false;
                let stats = self
                    .counters
                    .as_ref()
                    .filter(|_| self.chrome.visible())
                    .map(|counters| counters.hud(&self.latency))
                    .unwrap_or_default();
                let latched = self.latched.usages();
                let cursor_on = self.stream_for_open_device().cursor;
                {
                    let mut send = |actions: &[ui::gesture::Action]| {
                        if let Some(control) = token.as_ref() {
                            control.send_actions(actions);
                        }
                    };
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
                            cursor_on,
                            typing,
                            error: &error,
                            chrome: self.chrome.visible(),
                            alias,
                            control,
                            cursor,
                            latched: &latched,
                        },
                        &mut action,
                        &mut tapped,
                        Some(&mut self.gesture),
                        &mut send,
                    );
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
                if action.close {
                    self.close_session();
                    self.screen = crate::Screen::Device;
                    return;
                }
                if action.reconnect {
                    let mode = self.session_mode;
                    self.start_connect(mode);
                    return;
                }
                if action.settings {
                    self.stop_input();
                    self.screen = crate::Screen::ViewingSettings;
                    return;
                }
                if let Some(style) = action.typing {
                    self.stop_input();
                    self.preferences.direct_typing = style.code();
                    self.save_preferences();
                    self.chrome.hold();
                }
                if action.keyboard
                    && let Some(control) = token.as_ref()
                    && control.state() == crate::control::State::Holding
                {
                    self.stop_input();
                    let typing = ui::panels::Typing::of(self.preferences.direct_typing);
                    self.editor = crate::editor::Editor::open(
                        self.native,
                        control.can_paste(),
                        typing == ui::panels::Typing::Direct,
                    );
                    if self.editor.is_none() {
                        self.input_error = "无法打开系统输入法".to_owned();
                    }
                    self.chrome.show();
                    ui.ctx().request_repaint();
                }
                if action.toggle_mode {
                    self.stop_input();
                    let mode = self.gesture.mode().other();
                    self.gesture.set_mode(mode);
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
                if (action.toggle_cursor || action.quality.is_some())
                    && let Some(transport) = self.transport.clone()
                {
                    let mut stream = self.stream_for_open_device();
                    if action.toggle_cursor {
                        stream.cursor = !stream.cursor;
                    }
                    if let Some(tier) = action.quality {
                        stream.quality = tier_of(tier);
                        stream.bitrate_kbps = 0;
                    }
                    self.apply_stream(&transport, stream);
                }
            });
    }

    fn stop_input(&mut self) {
        self.editor = None;
        self.input_error.clear();
        self.latched.clear();
        self.gesture.release();
        if let Some(control) = &self.control {
            control.release_inputs();
        }
    }

    /// The dialog has its own Android window, so IME events cannot click
    /// the remote desktop. Never forward composition fragments or drafts: what
    /// arrives here is what the keyboard committed, in whichever style the
    /// viewer is set to.
    fn poll_editor(&mut self, ctx: &egui::Context, control: &crate::control::ControlChannel) {
        ctx.request_repaint_after(std::time::Duration::from_millis(25));
        if control.pasting() {
            return;
        }
        // Take what the keyboard committed before touching the app: the poll
        // borrows the editor, and the work below moves the session's state.
        let queued: Vec<String> = match &self.editor {
            Some(editor) => {
                let mut messages = Vec::new();
                while let Some(message) = editor.poll() {
                    messages.push(message);
                }
                messages
            }
            None => return,
        };
        let direct =
            ui::panels::Typing::of(self.preferences.direct_typing) == ui::panels::Typing::Direct;
        let now = std::time::Instant::now();
        for message in queued {
            match crate::ime::chunk(&message) {
                crate::ime::Chunk::Closed => {
                    // Whatever the keyboard left waiting leaves first: text a
                    // user typed must not go with the keyboard that typed it.
                    self.flush_typing(control);
                    self.editor = None;
                    self.chrome.show();
                    return;
                }
                crate::ime::Chunk::Backspace => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::BACKSPACE);
                }
                crate::ime::Chunk::Enter => {
                    self.flush_typing(control);
                    self.type_editor_key(control, crate::ui::keys::usage::ENTER);
                }
                crate::ime::Chunk::Text(text) => {
                    if direct {
                        // Direct typing keeps a word that needs a paste for a
                        // moment, so a Chinese sentence is one paste and not
                        // one per character.
                        if let Some(ready) = self.typing.push(&text, now) {
                            self.send_typing(control, &ready);
                        }
                    } else {
                        self.send_typing(control, &text);
                    }
                }
            }
        }
        if let Some(ready) = self.typing.due(now) {
            self.send_typing(control, &ready);
        }
    }

    /// Send whatever the direct style is still holding. Called before a key or
    /// a dismissal, so the order the user typed in is the order the host sees.
    fn flush_typing(&mut self, control: &crate::control::ControlChannel) {
        if let Some(ready) = self.typing.take() {
            self.send_typing(control, &ready);
        }
    }

    fn send_typing(&mut self, control: &crate::control::ControlChannel, text: &str) {
        match control.submit(text) {
            Ok(()) => self.input_error.clear(),
            Err(error) => self.input_error = error.to_owned(),
        }
    }

    /// One key the keyboard's own delete or return asked for. The direct style
    /// has no field to take it, so it goes to the host as a key the way a
    /// physical one does.
    fn type_editor_key(&mut self, control: &crate::control::ControlChannel, usage: u32) {
        control.tap_key(usage, &[]);
        self.input_error.clear();
    }

    /// Send `stream` to the running session and remember it for this device.
    fn apply_stream(
        &mut self,
        transport: &std::sync::Arc<crate::net::TransportChannel>,
        stream: StreamSettings,
    ) {
        let stream = prefs::sane(stream);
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
        self.pending_link = None;
        let device = self
            .open_device()
            .map(|device| device.alias)
            .unwrap_or_else(|| "这台设备".to_owned());
        let Some(device_id) = self.open.clone() else {
            self.screen = crate::Screen::Devices;
            return;
        };
        egui::CentralPanel::default()
            .frame(ui::controls::page_frame(ui.available_width()))
            .show(ui, |ui| {
                let action = ui::settings::header(ui, "观看设置");
                let stream = self.preferences.stream_for(&device_id);
                let mut model = model_of(stream);
                let state = self
                    .transport
                    .as_ref()
                    .and_then(|transport| transport.state());
                let effective = state
                    .as_ref()
                    .and_then(|state| state.effective_quality())
                    .map(tier_view);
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
                let mut copy_link = false;
                ui::controls::page_scroll("viewing-settings").show(ui, |ui| {
                    let action = ui::settings::body(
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
                        },
                    );
                    copy_link = action.copy_link;
                });
                let stream = prefs::sane(stream_of(model));
                let before =
                    prefs::sane(stream_of(model_of(self.preferences.stream_for(&device_id))));
                if stream != before {
                    self.copy_note.clear();
                    self.last_copied_link.clear();
                    if let Some(transport) = self.transport.clone() {
                        self.apply_stream(&transport, stream);
                    } else {
                        self.preferences.set_stream_for(&device_id, stream);
                        self.save_preferences();
                    }
                }
                if copy_link {
                    let link = crate::deeplink::format(
                        &device_id,
                        self.preferences.stream_for(&device_id),
                    );
                    let copied = self.native.copy_text(&link);
                    if !copied {
                        ui.ctx().copy_text(link.clone());
                    }
                    self.last_copied_link = link;
                    self.copy_note = if copied {
                        "链接已复制。".to_owned()
                    } else {
                        "无法写入系统剪贴板，请重试。".to_owned()
                    };
                }
                if action.back {
                    self.screen = if self.video.is_some() || self.connecting {
                        crate::Screen::Viewer
                    } else {
                        crate::Screen::Device
                    };
                }
            });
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
        cursor: stream.cursor,
    }
}

/// The saved stream a page's choices ask for. H.264 is the only codec this
/// controller decodes, so it is stated here rather than in the page. `fps` 0 is
/// 自动 and is kept as 0: it is what the page reads back as "follow the screen".
pub(crate) fn stream_of(model: Model) -> StreamSettings {
    StreamSettings {
        quality: tier_of(model.tier),
        bitrate_kbps: if model.tier == Tier::Custom {
            model.mbps * 1_000
        } else {
            0
        },
        fps: model.fps,
        codec: Some(farwing_protocol::session::Codec::H264),
        cursor: model.cursor,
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
        return "正在协商".to_owned();
    };
    let quality = state
        .effective_quality()
        .map(|quality| tier_view(quality).label())
        .unwrap_or("自动");
    match state.effective_fps() {
        Some(fps) => format!("{quality} · {fps} FPS"),
        None => quality.to_owned(),
    }
}
