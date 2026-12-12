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
                    self.open = None;
                    self.screen = crate::Screen::Devices;
                }
                if action.refresh {
                    self.start_refresh();
                }
                if page.watch {
                    self.start_connect();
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
                let error = transport
                    .as_ref()
                    .map(|transport| transport.error())
                    .unwrap_or_default();
                let summary = transport_summary(state.as_ref());
                let limit = state
                    .as_ref()
                    .and_then(|state| state.limits.as_ref())
                    .map(|limits| format!("上限 {}", tier_view(limits.best_quality()).label()))
                    .unwrap_or_default();
                let held = state
                    .as_ref()
                    .and_then(|state| state.settings)
                    .map(|settings| tier_view(settings.quality_of()))
                    .unwrap_or(Tier::Auto);
                let alias = self
                    .open_device()
                    .map(|device| device.alias)
                    .unwrap_or_default();
                let token = self.control.clone();
                let refusal = token
                    .as_ref()
                    .map(|control| match control.state() {
                        crate::control::State::Refused(why) => why,
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                let control = ui::viewer::Control {
                    state: token
                        .as_ref()
                        .map(|control| match control.state() {
                            crate::control::State::Viewing
                            | crate::control::State::Refused(_) => {
                                ui::viewer::ControlState::Viewing
                            }
                            crate::control::State::Asking => ui::viewer::ControlState::Asking,
                            crate::control::State::Holding => ui::viewer::ControlState::Holding,
                        })
                        .unwrap_or(ui::viewer::ControlState::Viewing),
                    granted: token.as_ref().is_none_or(|control| control.granted()),
                    held_by: token
                        .as_ref()
                        .and_then(|control| control.held_by())
                        .or_else(|| (!refusal.is_empty()).then_some(refusal)),
                    mode: self.gesture.mode(),
                };
                let cursor = (control.state == ui::viewer::ControlState::Holding
                    && control.mode == ui::gesture::Mode::Trackpad)
                    .then(|| self.gesture.cursor());
                let mut tapped = false;
                // The gesture state and the token channel are two pieces of
                // the app that the picture writes to while it draws, and the
                // picture closure already borrows the app; they travel
                // together for the length of the call.
                let latched = self.latched.usages();
                let mut gesture = std::mem::take(&mut self.gesture);
                {
                    let mut send = |actions: &[ui::gesture::Action]| {
                        if let Some(control) = token.as_ref() {
                            control.send_actions(actions);
                        }
                    };
                    ui::viewer::picture(
                        ui,
                        ui::viewer::Picture {
                            texture: self.video_texture.as_ref(),
                            size: self.video_size,
                            connecting: self.connecting,
                            status: &self.session_status,
                            summary: &summary,
                            limit: &limit,
                            held,
                            error: &error,
                            chrome: self.chrome.visible(),
                            alias,
                            control,
                            cursor,
                            latched: &latched,
                        },
                        &mut action,
                        &mut tapped,
                        Some(&mut gesture),
                        &mut send,
                    );
                }
                self.gesture = gesture;
                // A tap on the picture shows the controls, or puts them away
                // again: the HUD hides itself after a few seconds, and this is
                // how the user beats it to it.
                if tapped {
                    self.chrome.toggle();
                }
                // A take the host never answered stops being "asking" here,
                // where a frame is drawn anyway.
                if let Some(control) = self.control.clone() {
                    control.settle_turn();
                }
                if action.toggle_control {
                    if let Some(control) = self.control.clone() {
                        match control.state() {
                            crate::control::State::Holding => {
                                let released = self.gesture.release();
                                control.send_actions(&released);
                                control.release();
                            }
                            _ => {
                                control.take();
                            }
                        }
                        self.chrome.hold();
                    }
                }
                if action.toggle_mode {
                    let mode = self.gesture.mode().other();
                    // Releasing here means the host does not keep a button
                    // held by a finger that changed the rules under it.
                    let released = self.gesture.set_mode(mode);
                    if let Some(control) = self.control.clone() {
                        control.send_actions(&released);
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
                    control.tap_key(usage, &self.latched.usages());
                    self.chrome.hold();
                }
                if action.toggle_cursor
                    && let Some(transport) = self.transport.clone()
                {
                    let mut stream = self.stream_for_open_device();
                    stream.cursor = !stream.cursor;
                    self.apply_stream(&transport, stream);
                }
            });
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
                if copy_link {
                    // The platform clipboard, not egui's: on Android egui's is
                    // a string inside the app that nothing else can paste.
                    let copied = self.native.copy_text(&link);
                    if !copied {
                        ui.ctx().copy_text(link.clone());
                    }
                    self.copy_note = if copied {
                        "链接已复制。".to_owned()
                    } else {
                        "无法写入系统剪贴板，链接已放在下面的框里供手动选取。".to_owned()
                    };
                }
                let stream = prefs::sane(stream_of(model));
                let before =
                    prefs::sane(stream_of(model_of(self.preferences.stream_for(&device_id))));
                if stream != before {
                    // A change takes effect immediately when a session is up,
                    // and is saved either way so the next connect starts here.
                    if let Some(transport) = self.transport.clone() {
                        self.apply_stream(&transport, stream);
                    } else {
                        self.preferences.set_stream_for(&device_id, stream);
                        self.save_preferences();
                    }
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
