//! Cross-page session actions shared by the viewer, audio, screens and
//! display pages. Keeps `lib.rs` and `pages.rs` focused on layout and state.

use farwing_client_core::media::audio::MAX_VOLUME;

impl crate::ControllerApp {
    pub(crate) fn picture_effects(&self) -> crate::picture_tools::PictureEffects {
        crate::picture_tools::PictureEffects {
            sharpen: self.preferences.sharpen,
            filter: crate::picture_tools::ColorFilter::of(self.preferences.color_filter),
            crosshair: self.preferences.crosshair,
            grid: self.preferences.grid,
        }
    }

    pub(crate) fn stream_handle(
        &self,
    ) -> Option<
        farwing_client_core::features::stream_control::controller::handle::StreamControlHandle,
    > {
        self.transport.as_ref().map(|t| t.handle())
    }

    pub(crate) fn current_viewed_screen(&self) -> Option<i32> {
        if let Some(videos) = &self.videos
            && let Some(screen) = videos.current_screen()
        {
            return Some(screen);
        }
        if let Some(screen) = self.current_screen_override {
            return Some(screen);
        }
        self.stream_handle()
            .and_then(|h| h.snapshot().remote_display.map(|d| d.screen_id))
    }

    /// Switch the main view to a desktop/virtual screen id (capture + mouse
    /// mapping; the multi-track decoder binding also hooks in here).
    pub(crate) fn switch_main_screen(&mut self, screen_id: i32) {
        self.release_remote_inputs();
        let old_screen = self.current_viewed_screen();
        self.current_screen_override = Some(screen_id);
        if let Some(control) = &self.control {
            control.set_viewed_screen(screen_id);
        }
        if let Some(videos) = &self.videos {
            if let Err(error) = videos.switch_screen(screen_id) {
                self.input_error = error;
                return;
            }
        } else if let Some(handle) = self.stream_handle() {
            crate::runtime().spawn(async move {
                if let Err(error) = handle.set_screen_capture(screen_id, true).await {
                    log::warn!("switch screen {screen_id} failed: {error:#}");
                }
            });
        }
        self.transport.as_ref().map(|t| {
            t.set_track_index(
                self.videos
                    .as_ref()
                    .and_then(|v| v.current_track_index())
                    .unwrap_or(0),
            )
        });
        if let Some(old_id) = old_screen
            && old_id != screen_id
            && self.pip_screen != Some(old_id)
            && let Some(handle) = self.stream_handle()
        {
            crate::runtime().spawn(async move {
                let _ = handle.set_screen_capture(old_id, false).await;
            });
        }
    }

    pub(crate) fn open_camera_view(&mut self, camera_id: i32) {
        if self
            .videos
            .as_ref()
            .is_some_and(|v| v.switch_screen(camera_id).is_ok())
        {
            self.current_screen_override = Some(camera_id);
            if let Some(control) = &self.control {
                control.set_viewed_screen(camera_id);
            }
            return;
        }
        self.current_screen_override = Some(camera_id);
        if let Some(control) = &self.control {
            control.set_viewed_screen(camera_id);
        }
        if let Some(handle) = self.stream_handle() {
            crate::runtime().spawn(async move {
                if let Err(error) = handle.open_camera(camera_id).await {
                    log::warn!("open camera {camera_id} failed: {error:#}");
                }
            });
        }
    }

    pub(crate) fn set_pip_screen(&mut self, screen_id: Option<i32>) {
        let old = self.pip_screen;
        self.pip_screen = screen_id;
        if let Some(videos) = &self.videos {
            if let Err(error) = videos.set_pip_screen(screen_id) {
                self.input_error = error;
                return;
            }
            self.pip_screen = videos.pip_screen();
        } else if let Some(new_id) = screen_id
            && let Some(handle) = self.stream_handle()
        {
            crate::runtime().spawn(async move {
                if let Err(error) = handle.set_screen_capture(new_id, true).await {
                    log::warn!("PiP capture {new_id} failed: {error:#}");
                }
            });
        }
        if let Some(old_id) = old
            && old != screen_id
            && self.current_viewed_screen() != Some(old_id)
            && let Some(handle) = self.stream_handle()
        {
            crate::runtime().spawn(async move {
                let _ = handle.set_screen_capture(old_id, false).await;
            });
        }
    }

    pub(crate) fn request_all_files_access(&mut self) {
        if !crate::file_saf::open_all_files_settings() {
            self.input_error = "无法打开系统所有文件权限设置，请在系统设置中手动授予。".to_owned();
        } else {
            self.input_error = "授权完成后请返回本应用查看效果。".to_owned();
        }
    }

    pub(crate) fn pull_clipboard_now(&mut self) {
        if let Some(cb) = crate::net::clipboard() {
            match cb.pull_remote() {
                Ok(count) => {
                    self.clipboard_note = format!("已请求拉取远端剪贴板（{count} 种格式）");
                }
                Err(error) => {
                    self.clipboard_note = format!("拉取远端剪贴板失败：{error}");
                }
            }
            self.clipboard_dismissed = false;
        } else {
            self.clipboard_note = "剪贴板尚未连接，请稍后再试。".to_owned();
            self.clipboard_dismissed = false;
        }
    }

    pub(crate) fn clipboard_overlay_active(&mut self) -> bool {
        if self.clipboard_dismissed {
            return false;
        }
        let Some(cb) = crate::net::clipboard() else {
            return false;
        };
        let dl = cb.download_progress();
        if dl.active
            || !dl.message.is_empty()
            || cb.clipboard_error().is_some()
            || !self.clipboard_note.is_empty()
        {
            return true;
        }
        match cb.files_offer() {
            Some(off) => {
                if off.offer != self.last_clipboard_offer {
                    self.last_clipboard_offer = off.offer;
                    self.clipboard_dismissed = false;
                }
                !self.clipboard_dismissed
            }
            None => false,
        }
    }

    pub(crate) fn paint_clipboard_card(&mut self, ui: &egui::Ui, target: egui::Rect) {
        let Some(cb) = crate::net::clipboard() else {
            return;
        };
        if self.clipboard_dismissed {
            return;
        }
        let offer = cb.files_offer();
        let dl = cb.download_progress();
        let clip_error = cb.clipboard_error();
        let has_content = offer.is_some()
            || dl.active
            || !dl.message.is_empty()
            || clip_error.is_some()
            || !self.clipboard_note.is_empty();
        if !has_content {
            return;
        }

        let pos = egui::pos2(
            target.left() + 12.0,
            (target.bottom() - 12.0).max(target.top() + 180.0),
        );
        let mut action: u8 = 0; // 1 = download, 2 = dismiss offer, 3 = dismiss card, 4 = pull
        let mut download_offer_id = 0;
        egui::Window::new("剪贴板")
            .id(egui::Id::new("yonder-clipboard-offer-card"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(pos)
            .resizable(false)
            .collapsible(false)
            .max_width((target.width() - 24.0).clamp(200.0, 340.0))
            .frame(
                egui::Frame::window(ui.style())
                    .fill(crate::ui::theme::SURFACE)
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(ui.available_width().max(260.0).min(320.0));
                if let Some(off) = &offer {
                    let total_bytes: u64 = off
                        .items
                        .iter()
                        .filter(|i| {
                            i.attributes & crate::clipboard_formats::FILE_ATTRIBUTE_DIRECTORY == 0
                        })
                        .map(|i| i.size)
                        .sum();
                    ui.label(format!(
                        "被控端剪贴板含 {} 项文件（约 {:.1} MB）",
                        off.items.len(),
                        total_bytes as f64 / (1024.0 * 1024.0)
                    ));
                    for item in off.items.iter().take(3) {
                        ui.label(
                            egui::RichText::new(&item.path)
                                .size(12.0)
                                .color(crate::ui::theme::MUTED),
                        );
                    }
                    if off.items.len() > 3 {
                        ui.label(
                            egui::RichText::new(format!("… 以及另外 {} 项", off.items.len() - 3))
                                .size(12.0)
                                .color(crate::ui::theme::MUTED),
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!dl.active, egui::Button::new("下载到手机"))
                            .clicked()
                        {
                            action = 1;
                            download_offer_id = off.offer;
                        }
                        if ui.button("忽略").clicked() {
                            action = 2;
                            download_offer_id = off.offer;
                        }
                    });
                    ui.add_space(4.0);
                }
                if dl.active {
                    let frac = if dl.total_bytes > 0 {
                        (dl.done_bytes as f32 / dl.total_bytes as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    ui.add(egui::ProgressBar::new(frac).show_percentage());
                    ui.label(
                        egui::RichText::new(format!(
                            "正在下载：{:.1} / {:.1} MB（{}/{} 个文件）",
                            dl.done_bytes as f64 / (1024.0 * 1024.0),
                            dl.total_bytes as f64 / (1024.0 * 1024.0),
                            dl.done_files,
                            dl.total_files,
                        ))
                        .size(12.0),
                    );
                } else if !dl.message.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(&dl.message).size(12.0)).wrap());
                }
                if let Some(err) = &clip_error {
                    ui.colored_label(crate::ui::theme::RED, format!("剪贴板：{err}"));
                }
                if !self.clipboard_note.is_empty() {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&self.clipboard_note).size(12.0))
                            .wrap(),
                    );
                }
                ui.horizontal(|ui| {
                    if ui.small_button("拉取远端剪贴板").clicked() {
                        action = 4;
                    }
                    if ui.small_button("关闭").clicked() {
                        action = 3;
                    }
                });
                ui.label(
                    egui::RichText::new("卡片显示时暂停向桌面发送触控；点关闭恢复。")
                        .size(11.0)
                        .color(crate::ui::theme::MUTED),
                );
            });
        match action {
            1 => {
                let dest = crate::file_saf::default_local_root()
                    .unwrap_or_else(std::env::temp_dir)
                    .join("Clipboard");
                if let Err(err) = cb.download_files_offer(download_offer_id, vec![], dest) {
                    self.clipboard_note = format!("下载失败：{err}");
                } else {
                    self.clipboard_note.clear();
                }
            }
            2 => {
                cb.dismiss_files_offer(download_offer_id);
                self.clipboard_dismissed = true;
            }
            3 => {
                self.clipboard_dismissed = true;
                self.clipboard_note.clear();
            }
            4 => self.pull_clipboard_now(),
            _ => {}
        }
    }

    /// Shared touch-sized audio settings panel (used on its own page).
    pub(crate) fn render_audio_controls(&mut self, ui: &mut eframe::egui::Ui) {
        let state = self.audio.state();
        ui.horizontal_wrapped(|ui| {
            let label = if state.muted {
                "取消静音"
            } else {
                "静音"
            };
            if ui
                .add_sized([96.0, 40.0], eframe::egui::Button::new(label))
                .clicked()
            {
                self.audio.set_muted(!state.muted);
                self.preferences.audio_muted = !state.muted;
                self.save_preferences();
            }
            ui.label(format!(
                "桌面声音：{}",
                if state.receiving {
                    "正在播放"
                } else {
                    "等待音频流"
                }
            ));
        });
        ui.add_space(8.0);
        let mut volume = state.volume.min(MAX_VOLUME);
        if ui
            .add(eframe::egui::Slider::new(&mut volume, 0..=MAX_VOLUME).text("音量"))
            .changed()
        {
            self.audio.set_volume(volume);
            self.preferences.audio_volume = volume;
            self.save_preferences();
        }

        ui.add_space(12.0);
        if let Some(handle) = self.stream_handle() {
            let listening = handle.listening();
            let listen_label = if listening {
                "停止收听被控端麦克风"
            } else {
                "收听被控端麦克风"
            };
            if ui
                .add_sized(
                    [ui.available_width(), 42.0],
                    eframe::egui::Button::new(listen_label),
                )
                .clicked()
            {
                if let Err(error) = self.audio.set_listening(&handle, !listening) {
                    self.input_error = error;
                } else {
                    self.input_error.clear();
                }
            }

            ui.add_space(8.0);
            let mic_on = state.mic_enabled || state.mic_pending;
            let mic_label = if mic_on {
                "关闭手机麦克风（停止发送）"
            } else {
                "开启手机麦克风（发送给被控端）"
            };
            if ui
                .add_sized(
                    [ui.available_width(), 42.0],
                    eframe::egui::Button::new(mic_label),
                )
                .clicked()
            {
                if let Err(error) = self.audio.set_microphone(&handle, !mic_on) {
                    self.input_error = error;
                } else {
                    self.input_error.clear();
                }
            }
            ui.add_space(6.0);
            let mic_status = format!(
                "麦克风：{}{}{}",
                if state.mic_capturing {
                    "正在采集"
                } else if mic_on {
                    "等待开启"
                } else {
                    "已关闭"
                },
                if state.mic_remote_active {
                    " · 被控端正在接收"
                } else {
                    ""
                },
                if state.mic_device.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", state.mic_device)
                },
            );
            ui.label(
                eframe::egui::RichText::new(mic_status)
                    .size(13.0)
                    .color(crate::ui::theme::MUTED),
            );
            if !state.mic_configured {
                ui.label(
                    eframe::egui::RichText::new(
                        "提示：被控端尚未为本会话协商麦克风编码参数时无法开启麦克风。",
                    )
                    .size(12.0)
                    .color(crate::ui::theme::MUTED),
                );
            }
            if let Some(err) = &state.mic_error {
                ui.colored_label(crate::ui::theme::RED, format!("麦克风错误：{err}"));
            }
            let mut cinema = self.stream_for_open_device().cinema;
            if ui
                .checkbox(&mut cinema, "影院模式（音画同步优先平滑，延迟略高）")
                .changed()
            {
                self.audio.set_cinema(cinema);
                let mut stream = self.stream_for_open_device();
                stream.cinema = cinema;
                if let Some(id) = self.open.clone() {
                    self.preferences.set_stream_for(&id, stream);
                    self.save_preferences();
                }
            }
        } else {
            ui.label("连接建立后可收听被控端麦克风、开启手机麦克风或调整音量。");
            let mut cinema = self.stream_for_open_device().cinema;
            if ui
                .checkbox(&mut cinema, "影院模式（下次连接生效）")
                .changed()
            {
                self.audio.set_cinema(cinema);
                let mut stream = self.stream_for_open_device();
                stream.cinema = cinema;
                match self.open.clone() {
                    Some(id) => {
                        self.preferences.set_stream_for(&id, stream);
                    }
                    None => {
                        self.preferences.stream = stream;
                    }
                }
                self.save_preferences();
            }
        }
        if !self.input_error.is_empty() {
            ui.add_space(6.0);
            ui.colored_label(crate::ui::theme::RED, &self.input_error);
        }
    }
}
