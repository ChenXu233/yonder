//! Cross-page session actions shared by the viewer, audio, screens and
//! display pages. Keeps `lib.rs` and `pages.rs` focused on layout and state.

use crate::ui::theme::pal;
use std::time::{Duration, Instant};

use farwing_client_core::media::audio::MAX_VOLUME;

use crate::notices::{
    ClipboardBackStep, ClipboardCardMode, NoticeAction, NoticeCode, NoticeLevel,
    clipboard_back_step, clipboard_overlay_blocks_input, default_ttl,
};
use crate::permission::{
    MicCapGate, PermNoticeAction, PermNoticeKind, PermissionDecision, PermissionOutcome,
    PermissionProbe, classify_mic_capability, perm_notice_action, perm_notice_is_persistent,
    perm_notice_level,
};

/// Pure input-gate decision for the clipboard card: Capsule never blocks.
pub(crate) fn clipboard_blocks_input_pure(mode: ClipboardCardMode, expanded_open: bool) -> bool {
    clipboard_overlay_blocks_input(mode, expanded_open)
}

/// Pure Back transition for the clipboard card. Returns `(next_mode, dismissed)`.
/// Expanded with active download -> Capsule (download keeps running, not dismissed).
/// Expanded without download -> dismissed (card closes).
/// Capsule -> unchanged and not dismissed (Back passes through to later steps).
pub(crate) fn clipboard_back_transition_pure(
    mode: ClipboardCardMode,
    download_active: bool,
) -> (ClipboardCardMode, bool) {
    match clipboard_back_step(mode) {
        ClipboardBackStep::CollapseToCapsule => {
            if download_active {
                (ClipboardCardMode::Capsule, false)
            } else {
                (mode, true)
            }
        }
        ClipboardBackStep::PassThrough => (mode, false),
    }
}

pub(crate) struct AsyncSessionNotice {
    pub session_gen: u64,
    pub code: NoticeCode,
    pub detail: String,
    pub action: Option<NoticeAction>,
    pub clear_screen_if: Option<i32>,
    pub clear_pip_if: Option<i32>,
}

pub(crate) fn session_notice_key_for(code: NoticeCode) -> &'static str {
    match code {
        NoticeCode::ScreenSwitchFailed => "screen-switch",
        NoticeCode::PipSwitchFailed => "pip-switch",
        NoticeCode::CameraOpenFailed => "camera-open",
        NoticeCode::ListRefreshFailed => "list-refresh",
        NoticeCode::PrefsSaveFailed => "prefs-save",
        NoticeCode::MicEnableFailed => "mic-enable",
        NoticeCode::ClipboardPullFailed | NoticeCode::ClipboardPullRequested => "clipboard-pull",
        NoticeCode::ClipboardDownloadFailed | NoticeCode::ClipboardDownloadDone => {
            "clipboard-download-result"
        }
        NoticeCode::StorageSettingsFailed
        | NoticeCode::StorageSettingsOpened
        | NoticeCode::StorageAccessGranted => "storage-settings-result",
        _ => "session-action",
    }
}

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

    pub(crate) fn upsert_notice_now(
        &mut self,
        key: &str,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        ttl: Option<Duration>,
        persistent: bool,
        session_gen: u64,
        action: Option<NoticeAction>,
    ) -> u64 {
        self.notices.upsert_at(
            Instant::now(),
            key,
            level,
            code,
            detail,
            ttl,
            persistent,
            session_gen,
            action,
        )
    }

    pub(crate) fn push_action_failure(
        &mut self,
        key: &str,
        level: NoticeLevel,
        code: NoticeCode,
        detail: impl Into<String>,
        action: Option<NoticeAction>,
    ) {
        let session_gen = self.session_generation;
        self.upsert_notice_now(
            key,
            level,
            code,
            Some(detail.into()),
            Some(default_ttl(level)),
            false,
            session_gen,
            action,
        );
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
        let session_gen = self.session_generation;
        if let Some(videos) = &self.videos {
            if let Err(error) = videos.switch_screen(screen_id) {
                if self.current_screen_override == Some(screen_id) {
                    self.current_screen_override = old_screen;
                }
                self.push_action_failure(
                    "screen-switch",
                    NoticeLevel::Error,
                    NoticeCode::ScreenSwitchFailed,
                    error,
                    Some(NoticeAction::RetryScreen(screen_id)),
                );
                return;
            }
            self.notices.dismiss_key("screen-switch");
        } else if let Some(handle) = self.stream_handle() {
            let tx = self.async_notice_tx.clone();
            crate::runtime().spawn(async move {
                if let Err(error) = handle.set_screen_capture(screen_id, true).await {
                    log::warn!("switch screen {screen_id} failed: {error:#}");
                    let _ = tx.send(AsyncSessionNotice {
                        session_gen,
                        code: NoticeCode::ScreenSwitchFailed,
                        detail: format!("{error:#}"),
                        action: Some(NoticeAction::RetryScreen(screen_id)),
                        clear_screen_if: Some(screen_id),
                        clear_pip_if: None,
                    });
                }
            });
            self.notices.dismiss_key("screen-switch");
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
            self.notices.dismiss_key("camera-open");
            return;
        }
        self.current_screen_override = Some(camera_id);
        if let Some(control) = &self.control {
            control.set_viewed_screen(camera_id);
        }
        if let Some(handle) = self.stream_handle() {
            let session_gen = self.session_generation;
            let tx = self.async_notice_tx.clone();
            crate::runtime().spawn(async move {
                if let Err(error) = handle.open_camera(camera_id).await {
                    log::warn!("open camera {camera_id} failed: {error:#}");
                    let _ = tx.send(AsyncSessionNotice {
                        session_gen,
                        code: NoticeCode::CameraOpenFailed,
                        detail: format!("{error:#}"),
                        action: Some(NoticeAction::RetryCamera(camera_id)),
                        clear_screen_if: Some(camera_id),
                        clear_pip_if: None,
                    });
                }
            });
        }
    }

    pub(crate) fn set_pip_screen(&mut self, screen_id: Option<i32>) {
        let old = self.pip_screen;
        self.pip_screen = screen_id;
        if let Some(videos) = &self.videos {
            if let Err(error) = videos.set_pip_screen(screen_id) {
                self.pip_screen = old;
                if let Some(failed_id) = screen_id {
                    self.push_action_failure(
                        "pip-switch",
                        NoticeLevel::Error,
                        NoticeCode::PipSwitchFailed,
                        error,
                        Some(NoticeAction::RetryPip(Some(failed_id))),
                    );
                } else {
                    self.push_action_failure(
                        "pip-switch",
                        NoticeLevel::Error,
                        NoticeCode::PipSwitchFailed,
                        error,
                        Some(NoticeAction::RetryPip(old)),
                    );
                }
                return;
            }
            self.pip_screen = videos.pip_screen();
            self.notices.dismiss_key("pip-switch");
        } else if let Some(new_id) = screen_id
            && let Some(handle) = self.stream_handle()
        {
            let session_gen = self.session_generation;
            let tx = self.async_notice_tx.clone();
            crate::runtime().spawn(async move {
                if let Err(error) = handle.set_screen_capture(new_id, true).await {
                    log::warn!("PiP capture {new_id} failed: {error:#}");
                    let _ = tx.send(AsyncSessionNotice {
                        session_gen,
                        code: NoticeCode::PipSwitchFailed,
                        detail: format!("{error:#}"),
                        action: Some(NoticeAction::RetryPip(Some(new_id))),
                        clear_screen_if: None,
                        clear_pip_if: Some(new_id),
                    });
                }
            });
            self.notices.dismiss_key("pip-switch");
        } else {
            self.notices.dismiss_key("pip-switch");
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
        if crate::file_saf::open_all_files_settings() {
            self.storage_return_pending = true;
            self.storage_saw_unfocused = false;
            self.storage_return_started_ms = crate::perm_bridge::mono_ms();
            let now = Instant::now();
            self.notices.sync_condition(
                now,
                "storage-await-return",
                true,
                NoticeLevel::Info,
                NoticeCode::StorageSettingsOpened,
                None,
                None,
                true,
                0,
                None,
            );
            self.notices.dismiss_key("storage-settings-result");
        } else {
            self.storage_return_pending = false;
            let session_gen = 0;
            self.upsert_notice_now(
                "storage-settings-result",
                NoticeLevel::Warning,
                NoticeCode::StorageSettingsFailed,
                Some("MANAGE_EXTERNAL_STORAGE settings intent unavailable".to_owned()),
                Some(default_ttl(NoticeLevel::Warning)),
                false,
                session_gen,
                Some(NoticeAction::RetryStorageSettings),
            );
        }
    }

    pub(crate) fn pull_clipboard_now(&mut self) {
        let session_gen = self.session_generation;
        if let Some(cb) = crate::net::clipboard() {
            match cb.pull_remote() {
                Ok(_count) => {
                    self.upsert_notice_now(
                        "clipboard-pull",
                        NoticeLevel::Info,
                        NoticeCode::ClipboardPullRequested,
                        None,
                        Some(Duration::from_secs(4)),
                        false,
                        session_gen,
                        None,
                    );
                }
                Err(error) => {
                    self.push_action_failure(
                        "clipboard-pull",
                        NoticeLevel::Error,
                        NoticeCode::ClipboardPullFailed,
                        error,
                        Some(NoticeAction::RetryPullClipboard),
                    );
                }
            }
            self.clipboard_dismissed = false;
        } else {
            self.push_action_failure(
                "clipboard-pull",
                NoticeLevel::Warning,
                NoticeCode::ClipboardPullFailed,
                "clipboard endpoint not connected",
                Some(NoticeAction::RetryPullClipboard),
            );
            self.clipboard_dismissed = false;
        }
    }

    // ---------------- Clipboard card (Expanded / Capsule) ----------------

    pub(crate) fn clipboard_expanded_has_content(&self) -> bool {
        let Some(cb) = crate::net::clipboard() else {
            return false;
        };
        let dl = cb.download_progress();
        cb.files_offer().is_some()
            || dl.active
            || !dl.message.is_empty()
            || cb.clipboard_error().is_some()
    }

    pub(crate) fn clipboard_expanded_open(&self) -> bool {
        !self.clipboard_dismissed
            && self.clipboard_card_mode == ClipboardCardMode::Expanded
            && self.clipboard_expanded_has_content()
    }

    pub(crate) fn clipboard_capsule_open(&self) -> bool {
        if self.clipboard_dismissed || self.clipboard_card_mode != ClipboardCardMode::Capsule {
            return false;
        }
        crate::net::clipboard().is_some_and(|cb| {
            let dl = cb.download_progress();
            dl.active || cb.files_offer().is_some()
        })
    }

    pub(crate) fn clipboard_blocks_input(&self) -> bool {
        clipboard_blocks_input_pure(self.clipboard_card_mode, self.clipboard_expanded_open())
    }

    pub(crate) fn clipboard_back_expanded_open(&self) -> bool {
        self.clipboard_expanded_open()
    }

    /// X close on Expanded or Capsule: closes view and cleans `files_offer`
    /// (protocol release via `dismiss_files_offer`) so old offers never re-pop.
    /// An active download keeps running in background and still reports via notice.
    pub(crate) fn close_clipboard_card(&mut self) {
        self.clipboard_dismissed = true;
        if let Some(cb) = crate::net::clipboard() {
            let dl = cb.download_progress();
            if !dl.active
                && let Some(off) = cb.files_offer()
            {
                cb.dismiss_files_offer(off.offer);
            }
        }
    }

    /// Back on Expanded card: collapse to Capsule when a download is running;
    /// otherwise close the card view (never cancels download). Capsule never
    /// reaches this branch because `BackState.clipboard_overlay` is false then.
    pub(crate) fn clipboard_back_dismiss(&mut self) {
        let downloading = crate::net::clipboard().is_some_and(|cb| cb.download_progress().active);
        let (next_mode, dismissed) =
            clipboard_back_transition_pure(self.clipboard_card_mode, downloading);
        self.clipboard_card_mode = next_mode;
        self.clipboard_dismissed = dismissed;
    }

    pub(crate) fn clipboard_overlay_model(
        &self,
    ) -> Option<crate::ui::notices_ui::ClipboardOverlayModel> {
        let cb = crate::net::clipboard()?;
        let dl = cb.download_progress();
        let offer = cb.files_offer();
        if self.clipboard_card_mode == ClipboardCardMode::Capsule && !self.clipboard_capsule_open()
        {
            return None;
        }
        if self.clipboard_dismissed {
            return None;
        }
        if self.clipboard_card_mode == ClipboardCardMode::Expanded
            && !(offer.is_some()
                || dl.active
                || !dl.message.is_empty()
                || cb.clipboard_error().is_some())
        {
            return None;
        }

        let lang = crate::i18n::Lang::from_en(matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::En
        ));
        let t = crate::i18n::clipboard::clipboard_t(lang);
        let zh = lang.is_zh();
        let pct = if dl.total_bytes > 0 {
            ((dl.done_bytes as f64 / dl.total_bytes as f64) * 100.0).round() as u64
        } else {
            0
        };
        let capsule_text = if dl.active {
            if zh {
                crate::i18n::viewer::fmt_downloading_pct(crate::i18n::lang(), pct)
            } else {
                format!("Downloading {pct}%")
            }
        } else {
            format!("{} · {}", t.file_list, t.expand_details)
        };

        let mut offer_summary = None;
        let mut offer_lines = Vec::new();
        if let Some(off) = &offer {
            let total_bytes: u64 = off
                .items
                .iter()
                .filter(|i| i.attributes & crate::clipboard_formats::FILE_ATTRIBUTE_DIRECTORY == 0)
                .map(|i| i.size)
                .sum();
            offer_summary = Some(if zh {
                crate::i18n::viewer::fmt_clipboard_files_summary(
                    crate::i18n::lang(),
                    off.items.len(),
                    total_bytes as f64 / (1024.0 * 1024.0),
                )
            } else {
                format!(
                    "Host clipboard has {} items ({:.1} MB)",
                    off.items.len(),
                    total_bytes as f64 / (1024.0 * 1024.0)
                )
            });
            for item in off.items.iter().take(3) {
                offer_lines.push(item.path.clone());
            }
            if off.items.len() > 3 {
                offer_lines.push(if zh {
                    crate::i18n::files::fmt_delete_more(crate::i18n::lang(), off.items.len() - 3)
                } else {
                    format!("… and {} more", off.items.len() - 3)
                });
            }
        }

        Some(crate::ui::notices_ui::ClipboardOverlayModel {
            capsule: self.clipboard_card_mode == ClipboardCardMode::Capsule,
            title: t.title.to_owned(),
            capsule_text,
            offer_summary,
            offer_lines,
            show_progress: dl.active,
            progress_frac: if dl.total_bytes > 0 {
                (dl.done_bytes as f32 / dl.total_bytes as f32).clamp(0.0, 1.0)
            } else {
                0.0
            },
            progress_text: format!(
                "{:.1} / {:.1} MB ({}/{})",
                dl.done_bytes as f64 / (1024.0 * 1024.0),
                dl.total_bytes as f64 / (1024.0 * 1024.0),
                dl.done_files,
                dl.total_files
            ),
            message_text: if !dl.active && !dl.message.is_empty() {
                Some(dl.message.clone())
            } else {
                None
            },
            error_text: cb.clipboard_error(),
            can_download: !dl.active,
            active_download: dl.active,
            download_label: t.download_to_phone,
            dismiss_offer_label: t.dismiss_offer,
            pull_label: t.pull_remote_clipboard,
            minimize_label: t.minimize_to_capsule,
            cancel_download_label: t.cancel_download,
            close_label: t.close,
            expand_label: t.expand_details,
            hint_text: if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).dl_continue_min_note
            } else {
                "Minimize keeps downloading without blocking remote touch; X clears pending file offers"
            },
        })
    }

    pub(crate) fn handle_clipboard_ui_events(
        &mut self,
        events: Vec<crate::ui::notices_ui::ClipboardUiEvent>,
    ) {
        use crate::ui::notices_ui::ClipboardUiEvent as E;
        for event in events {
            match event {
                E::DownloadOffer => {
                    if let Some(cb) = crate::net::clipboard()
                        && let Some(off) = cb.files_offer()
                    {
                        let dest = crate::file_saf::default_local_root()
                            .unwrap_or_else(std::env::temp_dir)
                            .join("Clipboard");
                        match cb.download_files_offer(off.offer, vec![], dest) {
                            Ok(()) => {
                                self.clipboard_dismissed = false;
                                self.clipboard_card_mode = ClipboardCardMode::Capsule;
                                self.clipboard_dl_seen_active = true;
                                self.notices.dismiss_key("clipboard-pull");
                            }
                            Err(err) => {
                                self.push_action_failure(
                                    "clipboard-download-result",
                                    NoticeLevel::Warning,
                                    NoticeCode::ClipboardDownloadFailed,
                                    err,
                                    Some(NoticeAction::OpenClipboardCard),
                                );
                            }
                        }
                    }
                }
                E::DismissOffer => {
                    if let Some(cb) = crate::net::clipboard()
                        && let Some(off) = cb.files_offer()
                    {
                        cb.dismiss_files_offer(off.offer);
                    }
                }
                E::Minimize => {
                    self.clipboard_card_mode = ClipboardCardMode::Capsule;
                    self.clipboard_dismissed = false;
                }
                E::CancelDownload => {
                    if let Some(cb) = crate::net::clipboard() {
                        cb.cancel_download();
                    }
                }
                E::CloseCard => self.close_clipboard_card(),
                E::PullRemote => self.pull_clipboard_now(),
                E::ExpandCard => {
                    self.clipboard_card_mode = ClipboardCardMode::Expanded;
                    self.clipboard_dismissed = false;
                }
            }
        }
    }

    pub(crate) fn poll_clipboard_state(&mut self) {
        let now = Instant::now();
        let Some(cb) = crate::net::clipboard() else {
            self.clipboard_dl_seen_active = false;
            return;
        };
        if let Some(off) = cb.files_offer()
            && off.offer != self.last_clipboard_offer
        {
            self.last_clipboard_offer = off.offer;
            self.clipboard_dismissed = false;
            self.clipboard_card_mode = ClipboardCardMode::Expanded;
        }
        let dl = cb.download_progress();
        if dl.active {
            self.clipboard_dl_seen_active = true;
        } else if self.clipboard_dl_seen_active {
            self.clipboard_dl_seen_active = false;
            use crate::clipboard::ClipboardDownloadOutcome as O;
            match dl.outcome {
                O::Done => {
                    self.upsert_notice_now(
                        "clipboard-download-result",
                        NoticeLevel::Info,
                        NoticeCode::ClipboardDownloadDone,
                        Some(dl.message.clone()),
                        Some(default_ttl(NoticeLevel::Info)),
                        false,
                        self.session_generation,
                        Some(NoticeAction::OpenTransferList),
                    );
                }
                O::Failed => {
                    self.push_action_failure(
                        "clipboard-download-result",
                        NoticeLevel::Warning,
                        NoticeCode::ClipboardDownloadFailed,
                        dl.message.clone(),
                        Some(NoticeAction::OpenClipboardCard),
                    );
                }
                O::Cancelled | O::None | O::Active => {}
            }
        }
        // Clipboard endpoint error: condition-bound warning, removed as soon as cleared.
        let clip_err = cb.clipboard_error();
        let err_active = clip_err.is_some();
        self.notices.sync_condition(
            now,
            "clipboard-endpoint-error",
            err_active,
            NoticeLevel::Warning,
            NoticeCode::ClipboardPullFailed,
            clip_err,
            None,
            true,
            self.session_generation,
            err_active.then_some(NoticeAction::RetryPullClipboard),
        );
    }

    // ---------------- Microphone capability + permission flow ----------------

    pub(crate) fn mic_cap_input(&self) -> crate::permission::MicCapInput {
        let Some(handle) = self.stream_handle() else {
            return crate::permission::MicCapInput {
                hello_answered: false,
                mic_configured: false,
                mic_available: false,
                perms_known: false,
                mic_cap_granted: false,
                session_ready: false,
            };
        };
        let snap = handle.snapshot();
        let granted = handle.granted();
        let perms_known = granted.is_some();
        let mic_cap_granted = granted
            .as_ref()
            .is_some_and(|caps| caps.iter().any(|c| c == farwing_protocol::caps::MICROPHONE));
        crate::permission::MicCapInput {
            hello_answered: perms_known || snap.remote_display.is_some(),
            mic_configured: handle.microphone().configured(),
            mic_available: handle.microphone_available(),
            perms_known,
            mic_cap_granted,
            session_ready: snap.ready,
        }
    }

    pub(crate) fn mic_cap_gate(&self) -> MicCapGate {
        classify_mic_capability(self.mic_cap_input())
    }

    pub(crate) fn mic_permission_probe(&self) -> PermissionProbe {
        crate::perm_bridge::record_audio_probe(self.native.vm, self.window_focused)
    }

    /// Unified toggle entry for every microphone uplink button. Turning off never
    /// checks capability or OS permission. Turning on runs capability gate first.
    pub(crate) fn handle_mic_enable_click(&mut self) {
        let state = self.audio.state();
        let mic_on = state.mic_enabled || state.mic_pending || state.mic_capturing;
        if mic_on {
            let now_ms = crate::perm_bridge::mono_ms();
            let out = self.mic_perm.cancel_pending();
            self.consume_permission_outcome(now_ms, out);
            self.notices.dismiss_key("mic-perm");
            if let Some(handle) = self.stream_handle() {
                if let Err(error) = self.audio.set_microphone(&handle, false) {
                    self.push_action_failure(
                        "mic-enable",
                        NoticeLevel::Warning,
                        NoticeCode::MicEnableFailed,
                        error,
                        Some(NoticeAction::RetryMic),
                    );
                } else {
                    self.notices.dismiss_key("mic-enable");
                }
            }
            return;
        }
        if self.stream_handle().is_none() {
            let out = self.mic_perm.cancel_pending();
            self.consume_permission_outcome(crate::perm_bridge::mono_ms(), out);
            self.notices.dismiss_key("mic-perm");
            self.push_action_failure(
                "mic-enable",
                NoticeLevel::Warning,
                NoticeCode::MicEnableFailed,
                "session not connected",
                Some(NoticeAction::RetryMic),
            );
            return;
        }
        let now_ms = crate::perm_bridge::mono_ms();
        let probe = self.mic_permission_probe();
        let gate = self.mic_cap_gate();
        self.start_mic_enable_with(now_ms, probe, gate);
    }

    /// Testable seam: injects `(now_ms, probe, gate)` and runs machine + adapter.
    pub(crate) fn start_mic_enable_with(
        &mut self,
        now_ms: i64,
        probe: PermissionProbe,
        gate: MicCapGate,
    ) {
        let out = self.mic_perm.on_enable_click(now_ms, probe, gate);
        self.consume_permission_outcome(now_ms, out);
    }

    pub(crate) fn tick_mic_permission_with(
        &mut self,
        now_ms: i64,
        probe: PermissionProbe,
        gate: MicCapGate,
    ) {
        let out = self.mic_perm.tick(now_ms, probe, gate);
        self.consume_permission_outcome(now_ms, out);
    }

    pub(crate) fn consume_permission_outcome(&mut self, _now_ms: i64, out: PermissionOutcome) {
        // 1. Clear mic permission notice if instructed.
        if out.dismiss_mic_perm_notice {
            self.notices.dismiss_key("mic-perm");
        }
        // 2. Upsert mapped notice (level/persistent/action straight from helpers).
        if let Some(kind) = out.notice {
            let code = match kind {
                PermNoticeKind::Waiting => NoticeCode::MicPermWaiting,
                PermNoticeKind::Retryable => NoticeCode::MicPermRetryable,
                PermNoticeKind::Permanent => NoticeCode::MicPermPermanent,
                PermNoticeKind::Unsupported => NoticeCode::MicCapUnsupported,
                PermNoticeKind::NoCapPermission => NoticeCode::MicNoPermission,
                PermNoticeKind::Timeout => NoticeCode::MicNegotiationTimeout,
            };
            let action = match perm_notice_action(kind) {
                PermNoticeAction::None => None,
                PermNoticeAction::RetryPermission => Some(NoticeAction::RetryMicPermission),
                PermNoticeAction::OpenSettings => Some(NoticeAction::OpenSettings),
                PermNoticeAction::RetryEnable => Some(NoticeAction::RetryMic),
            };
            let persistent = perm_notice_is_persistent(kind);
            let level = perm_notice_level(kind);
            let ttl = if persistent {
                None
            } else {
                Some(default_ttl(level))
            };
            self.upsert_notice_now(
                "mic-perm",
                level,
                code,
                None,
                ttl,
                persistent,
                self.session_generation,
                action,
            );
        }
        // 3. Execute side-effect decision.
        match out.decision {
            PermissionDecision::None | PermissionDecision::Notice(_) => {}
            PermissionDecision::RequestPerm => {
                self.mic_perm_requests = self.mic_perm_requests.saturating_add(1);
                #[cfg(target_os = "android")]
                {
                    crate::perm_bridge::request_record_audio(self.native.vm);
                }
            }
            PermissionDecision::EnableMic => {
                self.mic_enable_dispatches = self.mic_enable_dispatches.saturating_add(1);
                self.notices.dismiss_key("mic-perm");
                if let Some(handle) = self.stream_handle() {
                    match self.audio.set_microphone(&handle, true) {
                        Ok(()) => {
                            self.notices.dismiss_key("mic-enable");
                        }
                        Err(error) => self.push_action_failure(
                            "mic-enable",
                            NoticeLevel::Warning,
                            NoticeCode::MicEnableFailed,
                            error,
                            Some(NoticeAction::RetryMic),
                        ),
                    }
                }
            }
            PermissionDecision::OpenSettings => {
                #[cfg(target_os = "android")]
                {
                    crate::perm_bridge::open_app_details_settings(self.native.vm);
                }
            }
        }
    }

    pub(crate) fn poll_mic_permission(&mut self, force: bool) {
        let now_ms = crate::perm_bridge::mono_ms();
        if !self.mic_perm.needs_poll() {
            if force && self.window_focused {
                let probe = self.mic_permission_probe();
                self.mic_perm.sync_passive_grant(probe);
            }
            return;
        }
        if !force
            && self
                .last_mic_perm_poll
                .is_some_and(|t| t.elapsed() < Duration::from_millis(180))
        {
            return;
        }
        self.last_mic_perm_poll = Some(Instant::now());
        let probe = self.mic_permission_probe();
        let gate = self.mic_cap_gate();
        self.tick_mic_permission_with(now_ms, probe, gate);
    }

    // ---------------- Notice action dispatch & W-12 poll driver ----------------

    pub(crate) fn handle_notice_ui_events(
        &mut self,
        events: Vec<crate::ui::notices_ui::NoticeUiEvent>,
    ) {
        use crate::ui::notices_ui::NoticeUiEvent as E;
        for event in events {
            match event {
                E::Dismiss(id) => {
                    self.notices.dismiss(id);
                }
                E::ToggleDetail(id) => {
                    self.notices.toggle_expanded(id);
                }
                E::RunAction(id, action) => {
                    let key = self
                        .notices
                        .get(id)
                        .map(|n| n.key.clone())
                        .unwrap_or_default();
                    if !key.is_empty() {
                        self.notices.dismiss_key(&key);
                    }
                    self.execute_notice_action(ui_action_to_notice(action));
                }
            }
        }
    }

    /// Jump to the Files page Tasks tab without closing the session. Shared by
    /// `NoticeAction::OpenTransferList` and the Viewer transfer badge.
    pub(crate) fn open_files_tasks_tab(&mut self) {
        self.files_page_state.open_tasks_tab();
        if self.transport.is_some() {
            self.stop_input();
            if self.screen != crate::Screen::Files {
                self.files_return = if self.screen == crate::Screen::Viewer {
                    crate::Screen::Viewer
                } else {
                    crate::Screen::Device
                };
            } else if self.video.is_some() {
                self.files_return = crate::Screen::Viewer;
            }
            self.screen = crate::Screen::Files;
        } else if self.session_device_id.is_some() || self.open.is_some() {
            self.stop_input();
            self.screen = crate::Screen::Files;
        } else {
            self.stop_input();
            self.screen = crate::Screen::Devices;
        }
    }

    pub(crate) fn execute_notice_action(&mut self, action: NoticeAction) {
        // Dismiss the source entry BEFORE running the action: success leaves it
        // cleared, while a still-failing retry immediately re-upserts its key.
        let key = match action {
            NoticeAction::RetryScreen(_) => "screen-switch",
            NoticeAction::RetryPip(_) => "pip-switch",
            NoticeAction::RetryCamera(_) => "camera-open",
            NoticeAction::RetryListRefresh => "list-refresh",
            NoticeAction::RetryPrefsSave => "prefs-save",
            NoticeAction::RetryPullClipboard => "clipboard-pull",
            NoticeAction::RetryStorageSettings => "storage-settings-result",
            _ => "",
        };
        if !key.is_empty() {
            self.notices.dismiss_key(key);
        }

        match action {
            NoticeAction::RetryScreen(id) => self.switch_main_screen(id),
            NoticeAction::RetryPip(opt) => self.set_pip_screen(opt),
            NoticeAction::RetryCamera(id) => self.open_camera_view(id),
            NoticeAction::RetryMic | NoticeAction::RetryMicPermission => {
                self.handle_mic_enable_click();
            }
            NoticeAction::OpenSettings => {
                if self.mic_perm.phase == crate::permission::PermPhase::DeniedPermanent {
                    let _ = self.mic_perm.on_settings_clicked();
                }
                #[cfg(target_os = "android")]
                crate::perm_bridge::open_app_details_settings(self.native.vm);
            }
            NoticeAction::RetryStorageSettings => self.request_all_files_access(),
            NoticeAction::RetryPullClipboard => self.pull_clipboard_now(),
            NoticeAction::OpenClipboardCard => {
                self.clipboard_dismissed = false;
                self.clipboard_card_mode = ClipboardCardMode::Expanded;
                if (self.video.is_some() || self.connecting)
                    && matches!(
                        self.screen,
                        crate::Screen::Audio
                            | crate::Screen::Screens
                            | crate::Screen::ViewingSettings
                            | crate::Screen::DisplayTools
                    )
                {
                    self.stop_input();
                    self.screen = crate::Screen::Viewer;
                }
            }
            NoticeAction::RetryListRefresh => {
                if self.screen != crate::Screen::Devices && self.token.trim().is_empty() {
                    return;
                }
                self.start_refresh();
            }
            NoticeAction::RetryPrefsSave => self.save_preferences(),
            NoticeAction::OpenDeviceList => {
                self.stop_input();
                self.settings_subpage = None;
                self.screen = crate::Screen::Devices;
            }
            NoticeAction::Relogin => self.sign_out(),
            NoticeAction::RequestNotifications => {
                #[cfg(target_os = "android")]
                {
                    crate::perm_bridge::request_post_notifications(self.native.vm);
                }
                self.notices.dismiss_key("notification-perm");
                self.notices.dismiss_key("notification-perm-optional");
            }
            NoticeAction::OpenTransferList => self.open_files_tasks_tab(),
        }
    }

    pub(crate) fn poll_w12(&mut self) {
        let now = Instant::now();
        self.notices.expire_at(now);

        // 1. Async screen/PiP/camera failures from worker tasks (generation checked).
        while let Ok(msg) = self.async_notice_rx.try_recv() {
            if msg.session_gen != self.session_generation {
                continue;
            }
            if let Some(id) = msg.clear_screen_if
                && self.current_screen_override == Some(id)
            {
                self.current_screen_override = None;
            }
            if let Some(id) = msg.clear_pip_if
                && self.pip_screen == Some(id)
            {
                self.pip_screen = None;
            }
            let level = NoticeLevel::Error;
            let key = session_notice_key_for(msg.code);
            self.upsert_notice_now(
                key,
                level,
                msg.code,
                Some(msg.detail),
                Some(default_ttl(level)),
                false,
                msg.session_gen,
                msg.action,
            );
        }

        // 2. Storage settings return state machine (condition-bound persistent wait).
        let storage_granted = crate::file_saf::is_all_files_access();
        let elapsed_ms = crate::perm_bridge::mono_ms() - self.storage_return_started_ms;
        let (next_pending, next_saw, ev) =
            crate::perm_bridge::storage_return_step(crate::perm_bridge::StorageReturnInput {
                pending: self.storage_return_pending,
                granted: self.storage_return_pending && storage_granted,
                window_focused: self.window_focused,
                saw_unfocused: self.storage_saw_unfocused,
                elapsed_ms,
            });
        self.storage_return_pending = next_pending;
        self.storage_saw_unfocused = next_saw;
        if next_pending {
            self.notices.sync_condition(
                now,
                "storage-await-return",
                true,
                NoticeLevel::Info,
                NoticeCode::StorageSettingsOpened,
                None,
                None,
                true,
                0,
                None,
            );
        } else {
            self.notices.sync_condition(
                now,
                "storage-await-return",
                false,
                NoticeLevel::Info,
                NoticeCode::StorageSettingsOpened,
                None,
                None,
                true,
                0,
                None,
            );
        }
        match ev {
            crate::perm_bridge::StorageReturnEvent::Granted => {
                self.all_files_access = true;
                self.last_all_files_check = Instant::now();
                self.upsert_notice_now(
                    "storage-settings-result",
                    NoticeLevel::Info,
                    NoticeCode::StorageAccessGranted,
                    None,
                    Some(Duration::from_secs(4)),
                    false,
                    0,
                    None,
                );
            }
            crate::perm_bridge::StorageReturnEvent::StillDeniedReturned => {
                self.upsert_notice_now(
                    "storage-settings-result",
                    NoticeLevel::Warning,
                    NoticeCode::StorageSettingsFailed,
                    Some("MANAGE_EXTERNAL_STORAGE still not granted".to_owned()),
                    Some(default_ttl(NoticeLevel::Warning)),
                    false,
                    0,
                    Some(NoticeAction::RetryStorageSettings),
                );
            }
            crate::perm_bridge::StorageReturnEvent::None => {}
        }
        if self.last_all_files_check.elapsed() >= Duration::from_secs(1) {
            self.all_files_access = storage_granted;
            self.last_all_files_check = Instant::now();
        }

        // 3. Microphone permission poll tick + mic_error condition notice.
        self.poll_mic_permission(false);
        let mic_err = self.audio.state().mic_error;
        let mic_err_active = mic_err.is_some();
        self.notices.sync_condition(
            now,
            "mic-uplink",
            mic_err_active,
            NoticeLevel::Warning,
            NoticeCode::MicUplinkRefused,
            mic_err,
            None,
            true,
            self.session_generation,
            None,
        );

        // 4. Transport / connection persistent condition notices (auto-removed when clear).
        let transport_err = self
            .transport
            .as_ref()
            .map(|t| t.error())
            .unwrap_or_default();
        let transport_active = !transport_err.is_empty();
        self.notices.sync_condition(
            now,
            "transport-error",
            transport_active,
            NoticeLevel::Warning,
            NoticeCode::TransportError,
            transport_active.then_some(transport_err),
            None,
            true,
            self.session_generation,
            None,
        );
        let conn_reason = self.connection_notice;
        let conn_active = conn_reason.is_some();
        self.notices.sync_condition(
            now,
            "connection-notice",
            conn_active,
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            conn_reason.map(str::to_owned),
            None,
            true,
            self.session_generation,
            None,
        );

        // 5. Clipboard download completion/failure and offer tracking.
        self.poll_clipboard_state();
    }

    /// Shared touch-sized audio settings panel (used on its own page).
    pub(crate) fn render_audio_controls(&mut self, ui: &mut eframe::egui::Ui) {
        let state = self.audio.state();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let label = if state.muted {
                crate::i18n::viewer::session_t(crate::i18n::lang()).unmute
            } else {
                crate::i18n::viewer::session_t(crate::i18n::lang()).mute
            };
            if ui
                .add_sized([96.0, 48.0], eframe::egui::Button::new(label))
                .clicked()
            {
                self.audio.set_muted(!state.muted);
                self.preferences.audio_muted = !state.muted;
                self.save_preferences();
            }
            ui.label(crate::i18n::viewer::fmt_desktop_audio_status(
                crate::i18n::lang(),
                &(crate::audio::audio_ui_status_of(&state).label(!matches!(
                    farwing_client_core::i18n::language(),
                    farwing_client_core::i18n::Language::En
                ))),
            ));
        });
        ui.add_space(8.0);
        let mut volume = state.volume.min(MAX_VOLUME);
        if ui
            .add(
                eframe::egui::Slider::new(&mut volume, 0..=MAX_VOLUME)
                    .text(crate::i18n::viewer::session_t(crate::i18n::lang()).volume),
            )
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
                crate::i18n::viewer::session_t(crate::i18n::lang()).stop_listen_mic
            } else {
                crate::i18n::viewer::session_t(crate::i18n::lang()).listen_mic
            };
            if ui
                .add_sized(
                    [ui.available_width(), 48.0],
                    eframe::egui::Button::new(listen_label),
                )
                .clicked()
            {
                if let Err(error) = self.audio.set_listening(&handle, !listening) {
                    self.push_action_failure(
                        "audio-listen",
                        NoticeLevel::Warning,
                        NoticeCode::TransportError,
                        error,
                        None,
                    );
                } else {
                    self.notices.dismiss_key("audio-listen");
                }
            }

            ui.add_space(8.0);
            let mic_on = state.mic_enabled || state.mic_pending;
            let mic_label = if mic_on {
                crate::i18n::viewer::session_t(crate::i18n::lang()).mic_disable
            } else {
                crate::i18n::viewer::session_t(crate::i18n::lang()).mic_enable
            };
            if ui
                .add_sized(
                    [ui.available_width(), 48.0],
                    eframe::egui::Button::new(mic_label),
                )
                .clicked()
            {
                self.handle_mic_enable_click();
            }
            ui.add_space(8.0);
            let mic_status = crate::i18n::viewer::fmt_mic_status_line(
                crate::i18n::lang(),
                if state.mic_capturing {
                    crate::i18n::viewer::session_t(crate::i18n::lang()).mic_capturing
                } else if mic_on || self.mic_perm.needs_poll() {
                    crate::i18n::viewer::session_t(crate::i18n::lang()).mic_waiting
                } else {
                    crate::i18n::viewer::session_t(crate::i18n::lang()).mic_off
                },
                if state.mic_remote_active {
                    crate::i18n::settings::settings_t(crate::i18n::lang()).mic_host_receiving_suffix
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
                    .color(pal().muted),
            );
            if let Some(err) = &state.mic_error {
                ui.label(
                    eframe::egui::RichText::new(crate::i18n::viewer::fmt_mic_status_error(
                        crate::i18n::lang(),
                        err,
                    ))
                    .size(12.0)
                    .color(pal().muted),
                );
            }
            let mut cinema = self.stream_for_open_device().cinema;
            if ui
                .checkbox(
                    &mut cinema,
                    crate::i18n::viewer::session_t(crate::i18n::lang()).cinema_live,
                )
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
            ui.label(crate::i18n::viewer::session_t(crate::i18n::lang()).audio_connect_hint);
            let mut cinema = self.stream_for_open_device().cinema;
            if ui
                .checkbox(
                    &mut cinema,
                    crate::i18n::viewer::session_t(crate::i18n::lang()).cinema_next_connect,
                )
                .changed()
            {
                self.audio.set_cinema(cinema);
                let mut stream = self.stream_for_open_device();
                stream.cinema = cinema;
                match self.open.clone() {
                    Some(id) => {
                        self.preferences.set_stream_for(&id, stream);
                        self.save_preferences();
                    }
                    None => {
                        self.preferences.stream = stream;
                        self.save_preferences();
                    }
                }
            }
        }
        if self.mic_perm.needs_poll() {
            ui.add_space(8.0);
            if ui
                .add_sized(
                    [ui.available_width(), 48.0],
                    eframe::egui::Button::new(
                        crate::i18n::settings::settings_t(crate::i18n::lang())
                            .mic_cancel_start_wait,
                    ),
                )
                .clicked()
            {
                let now_ms = crate::perm_bridge::mono_ms();
                let out = self.mic_perm.cancel_pending();
                self.consume_permission_outcome(now_ms, out);
            }
        }
    }
}

pub(crate) fn notice_action_to_ui(action: NoticeAction) -> crate::ui::notices_ui::UiNoticeAction {
    use crate::ui::notices_ui::UiNoticeAction as U;
    match action {
        NoticeAction::RetryScreen(v) => U::RetryScreen(v),
        NoticeAction::RetryPip(v) => U::RetryPip(v),
        NoticeAction::RetryCamera(v) => U::RetryCamera(v),
        NoticeAction::RetryMic => U::RetryMic,
        NoticeAction::RetryMicPermission => U::RetryMicPermission,
        NoticeAction::OpenSettings => U::OpenSettings,
        NoticeAction::RetryStorageSettings => U::RetryStorageSettings,
        NoticeAction::RetryPullClipboard => U::RetryPullClipboard,
        NoticeAction::OpenClipboardCard => U::OpenClipboardCard,
        NoticeAction::RetryListRefresh => U::RetryListRefresh,
        NoticeAction::RetryPrefsSave => U::RetryPrefsSave,
        NoticeAction::OpenDeviceList => U::OpenDeviceList,
        NoticeAction::Relogin => U::Relogin,
        NoticeAction::RequestNotifications => U::RequestNotifications,
        NoticeAction::OpenTransferList => U::OpenTransferList,
    }
}

pub(crate) fn ui_action_to_notice(action: crate::ui::notices_ui::UiNoticeAction) -> NoticeAction {
    use crate::ui::notices_ui::UiNoticeAction as U;
    match action {
        U::RetryScreen(v) => NoticeAction::RetryScreen(v),
        U::RetryPip(v) => NoticeAction::RetryPip(v),
        U::RetryCamera(v) => NoticeAction::RetryCamera(v),
        U::RetryMic => NoticeAction::RetryMic,
        U::RetryMicPermission => NoticeAction::RetryMicPermission,
        U::OpenSettings => NoticeAction::OpenSettings,
        U::RetryStorageSettings => NoticeAction::RetryStorageSettings,
        U::RetryPullClipboard => NoticeAction::RetryPullClipboard,
        U::OpenClipboardCard => NoticeAction::OpenClipboardCard,
        U::RetryListRefresh => NoticeAction::RetryListRefresh,
        U::RetryPrefsSave => NoticeAction::RetryPrefsSave,
        U::OpenDeviceList => NoticeAction::OpenDeviceList,
        U::Relogin => NoticeAction::Relogin,
        U::RequestNotifications => NoticeAction::RequestNotifications,
        U::OpenTransferList => NoticeAction::OpenTransferList,
    }
}

pub(crate) fn notice_action_label(
    action: NoticeAction,
    lang: crate::notices::TextLang,
) -> &'static str {
    let zh = lang.is_zh();
    match action {
        NoticeAction::RetryScreen(_) | NoticeAction::RetryPip(_) | NoticeAction::RetryCamera(_) => {
            if zh {
                crate::i18n::settings::controls_t(crate::i18n::lang()).retry
            } else {
                "Retry"
            }
        }
        NoticeAction::RetryMic => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).mic_retry_enable
            } else {
                "Retry mic"
            }
        }
        NoticeAction::RetryMicPermission => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).retry_request_again
            } else {
                "Request again"
            }
        }
        NoticeAction::OpenSettings => {
            if zh {
                crate::i18n::sysmsg::sys_t(crate::i18n::lang()).go_settings_label
            } else {
                "Open settings"
            }
        }
        NoticeAction::RetryStorageSettings => {
            if zh {
                crate::i18n::sysmsg::sys_t(crate::i18n::lang()).go_settings_label
            } else {
                "Open settings"
            }
        }
        NoticeAction::RetryPullClipboard => {
            if zh {
                crate::i18n::clipboard::clipboard_t(crate::i18n::lang()).retry_pull
            } else {
                "Retry pull"
            }
        }
        NoticeAction::OpenClipboardCard => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).open_clipboard_card
            } else {
                "Open clipboard"
            }
        }
        NoticeAction::RetryListRefresh => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).retry_refresh_action
            } else {
                "Retry refresh"
            }
        }
        NoticeAction::RetryPrefsSave => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).retry_save_action
            } else {
                "Retry save"
            }
        }
        NoticeAction::OpenDeviceList => {
            if zh {
                crate::i18n::devices::devices_t(crate::i18n::lang()).device_list_title
            } else {
                "Devices"
            }
        }
        NoticeAction::Relogin => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).relogin_action
            } else {
                "Sign in again"
            }
        }
        NoticeAction::RequestNotifications => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).request_notification_perm
            } else {
                "Allow notifications"
            }
        }
        NoticeAction::OpenTransferList => {
            if zh {
                crate::i18n::settings::settings_t(crate::i18n::lang()).view_transfer_action
            } else {
                "View transfers"
            }
        }
    }
}

impl crate::ControllerApp {
    pub(crate) fn handle_audio_badge_action(
        &mut self,
        action: crate::ui::viewer::AudioBadgeAction,
    ) {
        use crate::ui::viewer::AudioBadgeAction as A;
        match action {
            A::ToggleMic => self.handle_mic_enable_click(),
            A::CancelMicWait => {
                let out = self.mic_perm.cancel_pending();
                self.consume_permission_outcome(crate::perm_bridge::mono_ms(), out);
                self.notices.dismiss_key("mic-perm");
            }
            A::ToggleMute => {
                let settings = self.audio.settings();
                let next_muted = !settings.muted;
                if !next_muted && settings.volume == 0 {
                    self.audio.set_volume(50);
                    self.preferences.audio_volume = 50;
                }
                self.audio.set_muted(next_muted);
                self.preferences.audio_muted = next_muted;
                self.save_preferences();
            }
        }
    }

    pub(crate) fn poll_audio_power(&mut self) {
        let in_session = self.transport.is_some() || self.control.is_some();
        let (next_flag, action) = crate::audio::audio_power_step(
            in_session,
            self.window_focused,
            self.preferences.background_audio,
            self.audio_bg_suspended,
        );
        self.audio_bg_suspended = next_flag;
        match action {
            crate::audio::AudioPowerAction::SuspendForBackground => {
                self.audio.suspend_playback();
                self.audio.release_audio();
            }
            crate::audio::AudioPowerAction::ResumeForForeground => {
                self.audio.resume_playback();
                self.audio.focus_audio();
            }
            crate::audio::AudioPowerAction::None => {}
        }
    }

    pub(crate) fn poll_transfer_fg(&mut self) {
        use std::time::Instant;
        let now_ms = crate::perm_bridge::mono_ms().max(0) as u64;
        let (active_count, done, total) = self
            .file_manager
            .as_ref()
            .map(|m| m.active_transfer_summary())
            .unwrap_or((0, 0, 0));
        let has_active_tasks = active_count > 0;
        let notif_needed = match self.transfer_notif_probe {
            Some((at, val)) if now_ms.saturating_sub(at) < 1000 => val,
            _ => {
                let val = crate::perm_bridge::post_notifications_permission_needed(self.native.vm);
                self.transfer_notif_probe = Some((now_ms, val));
                val
            }
        };
        let zh = matches!(
            farwing_client_core::i18n::language(),
            farwing_client_core::i18n::Language::ZhCn
        );
        let input = crate::transfer_fg::TransferFgInput {
            has_active_tasks,
            active_count,
            progress: done,
            max: total,
            in_foreground: self.window_focused,
            session_gen: self.session_generation,
            notifications_permission_needed: notif_needed,
            zh,
        };
        let mut backend = crate::transfer_fg::AndroidTransferFgBackend { vm: self.native.vm };
        let outcome = self.transfer_fg.step(now_ms, &input, &mut backend);
        crate::transfer_fg::apply_outcome_to_notices(
            &outcome,
            &mut self.notices,
            self.session_generation,
            Instant::now(),
        );
    }

    pub(crate) fn stop_transfer_fg_now(&mut self) {
        let mut backend = crate::transfer_fg::AndroidTransferFgBackend { vm: self.native.vm };
        self.transfer_fg.stop_now(&mut backend);
        self.notices
            .dismiss_key(crate::transfer_fg::FG_UNAVAILABLE_KEY);
        self.notices.dismiss_key(crate::transfer_fg::FG_BUDGET_KEY);
    }
}
