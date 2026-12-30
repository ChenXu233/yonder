//! Unified Back state machine, predictive Back preview and leave-session gate (W-03).
//!
//! `compute_back` is a pure, total function over `BackState`: one Back press
//! dismisses exactly one layer, and inside the viewer it never closes the
//! session. Session teardown only happens through explicit leave-session
//! actions (`request_leave_session`), which guards active file transfers.

use super::{ControllerApp, Screen};
use crate::ui::theme::pal;
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum LeaveTarget {
    #[default]
    Device,
    /// Leave back to the device list (supported by the gate and unit-tested).
    #[allow(dead_code)]
    Devices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaveModalAction {
    None,
    ContinueBackground,
    CancelTransfersAndExit,
    CancelLeave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BackAction {
    /// Back was already consumed by the local IME closing its keyboard.
    ConsumeBackOnly,
    CloseLeaveConfirm,
    CloseDeepLinkConfirm,
    CloseSignOutConfirm,
    CloseResetIdentityConfirm,
    CloseCertDialog,
    /// Cancel in-flight sign-in or session restore (delegates to `cancel_auth`).
    CancelLogin,
    /// Close the remote-input editor dialog and release remote keys without
    /// flushing Coalesce drafts.
    CloseRemoteKeyboard,
    FilesBack,
    DismissIme,
    DismissClipboardOverlay,
    CloseViewerSheet,
    ExitAnnotation,
    CancelUnconfirmedGesture,
    ClearLatched,
    CancelConnect,
    ResetZoom,
    ShowHud,
    HideHud,
    CommitSettingsDraft,
    CloseSettingsSubpage,
    LeaveSettings,
    LeaveSubScreen,
    LeaveDeviceDetail,
    /// Explicitly move the task to background; never finishes the Activity.
    MoveTaskToBack,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BackState {
    pub(crate) back_override: Option<BackAction>,
    pub(crate) ime_back_consumed: bool,
    pub(crate) leave_confirm_open: bool,
    pub(crate) deep_link_confirm_open: bool,
    pub(crate) sign_out_confirm_open: bool,
    pub(crate) reset_identity_confirm_open: bool,
    pub(crate) cert_dialog_open: bool,
    pub(crate) auth_busy: bool,
    pub(crate) remote_editor_open: bool,
    pub(crate) files_has_open_layer: bool,
    pub(crate) ime_visible: bool,
    pub(crate) clipboard_overlay: bool,
    pub(crate) viewer_sheet_open: bool,
    pub(crate) annotation_open: bool,
    pub(crate) gesture_unconfirmed: bool,
    pub(crate) latched_active: bool,
    pub(crate) settings_draft_open: bool,
    pub(crate) settings_subpage_open: bool,
    pub(crate) connecting: bool,
    pub(crate) zoomed: bool,
    pub(crate) hud_visible: bool,
    pub(crate) screen: Screen,
}

impl Default for BackState {
    fn default() -> Self {
        Self {
            back_override: None,
            ime_back_consumed: false,
            leave_confirm_open: false,
            deep_link_confirm_open: false,
            sign_out_confirm_open: false,
            reset_identity_confirm_open: false,
            cert_dialog_open: false,
            auth_busy: false,
            remote_editor_open: false,
            files_has_open_layer: false,
            ime_visible: false,
            clipboard_overlay: false,
            viewer_sheet_open: false,
            annotation_open: false,
            gesture_unconfirmed: false,
            latched_active: false,
            settings_draft_open: false,
            settings_subpage_open: false,
            connecting: false,
            zoomed: false,
            hud_visible: true,
            screen: Screen::SignIn,
        }
    }
}

/// Top-most-first Back matrix. Pure and idempotent: given the same snapshot it
/// always returns the same action and touches no state itself.
pub(crate) fn compute_back(s: &BackState) -> BackAction {
    if let Some(action) = s.back_override {
        return action;
    }
    if s.ime_back_consumed {
        return BackAction::ConsumeBackOnly;
    }
    if s.deep_link_confirm_open {
        return BackAction::CloseDeepLinkConfirm;
    }
    if s.leave_confirm_open {
        return BackAction::CloseLeaveConfirm;
    }
    // A1 auth modals keep their relative order on their screens.
    if s.screen == Screen::Devices && s.sign_out_confirm_open {
        return BackAction::CloseSignOutConfirm;
    }
    if s.reset_identity_confirm_open {
        return BackAction::CloseResetIdentityConfirm;
    }
    if s.cert_dialog_open {
        return BackAction::CloseCertDialog;
    }
    // A1 sign-in cancel sits after A1 modals and before page IME/navigation.
    if s.screen == Screen::SignIn && s.auth_busy {
        return BackAction::CancelLogin;
    }
    if s.remote_editor_open {
        return BackAction::CloseRemoteKeyboard;
    }
    if s.screen == Screen::Files && s.files_has_open_layer {
        return BackAction::FilesBack;
    }
    if s.ime_visible {
        return BackAction::DismissIme;
    }
    if s.screen == Screen::Files {
        return BackAction::FilesBack;
    }
    if s.screen == Screen::Viewer {
        if s.clipboard_overlay {
            return BackAction::DismissClipboardOverlay;
        }
        if s.viewer_sheet_open {
            return BackAction::CloseViewerSheet;
        }
        if s.annotation_open {
            return BackAction::ExitAnnotation;
        }
        if s.gesture_unconfirmed {
            return BackAction::CancelUnconfirmedGesture;
        }
    }
    if s.latched_active {
        return BackAction::ClearLatched;
    }
    match s.screen {
        Screen::Viewer => {
            if s.connecting {
                BackAction::CancelConnect
            } else if s.zoomed {
                BackAction::ResetZoom
            } else if !s.hud_visible {
                BackAction::ShowHud
            } else {
                BackAction::HideHud
            }
        }
        Screen::ViewingSettings => {
            if s.settings_draft_open {
                BackAction::CommitSettingsDraft
            } else if s.settings_subpage_open {
                BackAction::CloseSettingsSubpage
            } else {
                BackAction::LeaveSettings
            }
        }
        Screen::Audio | Screen::Screens | Screen::DisplayTools => BackAction::LeaveSubScreen,
        Screen::Device => BackAction::LeaveDeviceDetail,
        Screen::Devices | Screen::SignIn => BackAction::MoveTaskToBack,
        // Handled by the unconditional Files arm above; keep exhaustive without wildcard surprises.
        Screen::Files => BackAction::FilesBack,
    }
}

/// Transient visual-only predictive Back gesture state (never holds session data).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(crate) struct BackPreview {
    pub(crate) active: bool,
    /// Progress in `0.0..=1.0`.
    pub(crate) progress: f32,
    /// Swipe edge: 0 = left, 1 = right.
    pub(crate) edge: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BackSignal {
    Start { edge: u8 },
    Progress { permille: u32, edge: u8 },
    Cancel,
    Invoke,
}

fn parse_edge(text: &str) -> Option<u8> {
    match text.trim() {
        "0" => Some(0),
        "1" => Some(1),
        _ => None,
    }
}

/// Parse newline-delimited `BackBridge.poll()` lines. Malformed or unknown lines
/// are skipped individually; progress permille outside 0..=1000 is clamped.
pub(crate) fn parse_back_batch(raw: &str) -> Vec<BackSignal> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if line == "c" {
            out.push(BackSignal::Cancel);
            continue;
        }
        if line == "i" {
            out.push(BackSignal::Invoke);
            continue;
        }
        if let Some(rest) = line.strip_prefix("s:") {
            if let Some(edge) = parse_edge(rest) {
                out.push(BackSignal::Start { edge });
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("p:") {
            if let Some((p_text, e_text)) = rest.split_once(':')
                && let Ok(permille) = p_text.trim().parse::<u32>()
                && let Some(edge) = parse_edge(e_text)
            {
                out.push(BackSignal::Progress {
                    permille: permille.min(1000),
                    edge,
                });
            }
        }
    }
    out
}

/// Apply a batch of Back signals to the preview and return how many committed
/// Back invocations must run. Start/Progress only touch `preview`; Cancel and
/// Invoke reset `preview` (Cancel returns 0, Invoke counts 1 each).
pub(crate) fn reduce_back_signals(preview: &mut BackPreview, signals: &[BackSignal]) -> usize {
    let mut invokes = 0usize;
    for signal in signals {
        match signal {
            BackSignal::Start { edge } => {
                *preview = BackPreview {
                    active: true,
                    progress: 0.0,
                    edge: *edge,
                };
            }
            BackSignal::Progress { permille, edge } => {
                preview.active = true;
                preview.progress = (*permille as f32 / 1000.0).clamp(0.0, 1.0);
                preview.edge = *edge;
            }
            BackSignal::Cancel => {
                *preview = BackPreview::default();
            }
            BackSignal::Invoke => {
                *preview = BackPreview::default();
                invokes = invokes.saturating_add(1);
            }
        }
    }
    invokes
}

struct LeaveText {
    title: &'static str,
    note: &'static str,
    background: &'static str,
    cancel_transfers: &'static str,
    stay: &'static str,
}

const LEAVE_ZH: LeaveText = LeaveText {
    title: "文件仍在传输",
    note: "会话正在后台传输文件，离开前请选择如何处理这些任务。",
    background: "继续后台",
    cancel_transfers: "取消传输并退出",
    stay: "取消离开",
};

const LEAVE_EN: LeaveText = LeaveText {
    title: "Transfers in progress",
    note: "Files are transferring over this session. What should happen to them?",
    background: "Continue in background",
    cancel_transfers: "Cancel transfers & exit",
    stay: "Stay",
};

const LEAVE_MODAL_CONTENT_H: f32 = 290.0;

fn leave_text() -> &'static LeaveText {
    if matches!(
        farwing_client_core::i18n::language(),
        farwing_client_core::i18n::Language::En
    ) {
        &LEAVE_EN
    } else {
        &LEAVE_ZH
    }
}

/// Fixed vertical button slots relative to the modal's content rectangle.
/// Pure so tests can verify fixed y offsets, heights >= 48 and gaps >= 8.
pub(crate) fn leave_modal_button_rects(content_rect: egui::Rect) -> [egui::Rect; 3] {
    const H: f32 = 52.0;
    const GAP: f32 = 12.0;
    const TOP: f32 = 104.0;
    let x = content_rect.left();
    let w = content_rect.width();
    std::array::from_fn(|i| {
        let y = content_rect.top() + TOP + i as f32 * (H + GAP);
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, H))
    })
}

fn leave_modal_button(
    ui: &egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    label: &str,
    fill: egui::Color32,
    text_color: egui::Color32,
) -> egui::Response {
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let bg = if response.is_pointer_button_down_on() {
            fill.gamma_multiply(0.85)
        } else if response.hovered() {
            fill.gamma_multiply(1.12)
        } else {
            fill
        };
        ui.painter().rect_filled(rect, 8.0, bg);
        let mut job = egui::text::LayoutJob::simple_singleline(
            label.to_owned(),
            egui::FontId::proportional(14.0),
            text_color,
        );
        job.wrap.max_width = (rect.width() - 16.0).max(1.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.halign = egui::Align::Center;
        let galley = ui.painter().layout_job(job);
        let pos = egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(pos, galley, text_color);
    }
    response
}

/// Draw the fixed three-option active-transfer leave confirmation modal.
pub(crate) fn draw_leave_confirm_modal(
    ctx: &egui::Context,
    opened_this_frame: bool,
) -> LeaveModalAction {
    use crate::ui::theme;
    let t = leave_text();
    let screen_w = ctx.content_rect().width();
    let outer_w = ((screen_w - 32.0).max(240.0)).min(380.0);
    let content_w = (outer_w - 34.0).max(200.0);
    let frame = egui::Frame::new()
        .fill(pal().surface)
        .stroke(egui::Stroke::new(1.0, pal().line))
        .corner_radius(theme::PANEL_RADIUS)
        .inner_margin(egui::Margin::symmetric(17, 17));

    let modal_resp = egui::Modal::new(egui::Id::new("session-leave-confirm"))
        .frame(frame)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(content_w, LEAVE_MODAL_CONTENT_H),
                egui::Sense::hover(),
            );
            let buttons = leave_modal_button_rects(rect);
            ui.painter().text(
                egui::pos2(rect.left(), rect.top() + 22.0),
                egui::Align2::LEFT_CENTER,
                t.title,
                egui::FontId::proportional(17.0),
                pal().text,
            );
            ui.painter().text(
                egui::pos2(rect.left(), rect.top() + 56.0),
                egui::Align2::LEFT_CENTER,
                t.note,
                egui::FontId::proportional(13.0),
                pal().muted,
            );
            let bg = leave_modal_button(
                ui,
                buttons[0],
                egui::Id::new("session-leave-background"),
                t.background,
                pal().sidebar,
                pal().accent_light,
            );
            let cancel_all = leave_modal_button(
                ui,
                buttons[1],
                egui::Id::new("session-leave-cancel-transfers"),
                t.cancel_transfers,
                egui::Color32::from_rgb(150, 42, 52),
                egui::Color32::WHITE,
            );
            let stay = leave_modal_button(
                ui,
                buttons[2],
                egui::Id::new("session-leave-stay"),
                t.stay,
                pal().sidebar,
                pal().text,
            );
            if cancel_all.clicked() {
                LeaveModalAction::CancelTransfersAndExit
            } else if bg.clicked() {
                LeaveModalAction::ContinueBackground
            } else if stay.clicked() {
                LeaveModalAction::CancelLeave
            } else {
                LeaveModalAction::None
            }
        });

    if !opened_this_frame && modal_resp.backdrop_response.clicked() {
        return LeaveModalAction::CancelLeave;
    }
    modal_resp.inner
}

impl ControllerApp {
    /// Snapshot every layer that can answer a Back press, read-only.
    pub(crate) fn back_state(&mut self, ctx: &egui::Context) -> BackState {
        let settings_draft_open = ctx.data(|d| {
            d.get_temp::<bool>(crate::ui::settings::rate_draft_open_id())
                .unwrap_or(false)
        });
        let clipboard_overlay =
            self.screen == Screen::Viewer && self.clipboard_back_expanded_open();
        BackState {
            back_override: if self.selectable_link_fallback.is_some()
                && self.back_override.is_none()
            {
                Some(BackAction::CloseLeaveConfirm)
            } else {
                self.back_override
            },
            ime_back_consumed: self.overlay_bridge.ime_back_consumed,
            leave_confirm_open: self.leave_confirm.is_some(),
            deep_link_confirm_open: self.pending_link_switch.is_some(),
            sign_out_confirm_open: self.confirm_sign_out,
            reset_identity_confirm_open: self.confirm_reset_identity,
            cert_dialog_open: self.cert_dialog_open,
            auth_busy: self.auth_busy(),
            remote_editor_open: self.editor.is_some(),
            files_has_open_layer: self.screen == Screen::Files
                && self.files_page_state.has_open_layer(),
            ime_visible: self.overlay_bridge.ime_visible_for_back(),
            clipboard_overlay,
            viewer_sheet_open: self.screen == Screen::Viewer && self.viewer.has_open_sheet(),
            annotation_open: self.annotation_open,
            gesture_unconfirmed: self.gesture.active(),
            latched_active: !self.latched.usages().is_empty(),
            settings_draft_open: self.screen == Screen::ViewingSettings && settings_draft_open,
            settings_subpage_open: self.settings_subpage.is_some(),
            connecting: self.connecting,
            zoomed: self.viewer.viewport.is_zoomed(),
            hud_visible: self.chrome.visible(),
            screen: self.screen,
        }
    }

    /// Run the single top-most Back layer for the current state. Shared by
    /// system Back, header back buttons and viewer bar/tool-rail back buttons.
    pub(crate) fn perform_back(&mut self, ctx: &egui::Context) {
        let action = compute_back(&self.back_state(ctx));
        self.execute_back(action, ctx);
    }

    /// Trigger collection only: Android predictive/invoked bridge, native viewer
    /// Back counter and egui BrowserBack/Escape keys all funnel into at most one
    /// `perform_back` per frame (extra counts stay queued for later frames).
    pub(crate) fn handle_back(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "android")]
        {
            if self.back_bridge.is_none() {
                self.back_bridge = bridge::Bridge::new(self.native, ctx);
            }
            if let Some(bridge) = &self.back_bridge {
                let raw = bridge.poll();
                if !raw.is_empty() {
                    let signals = parse_back_batch(&raw);
                    let invokes = reduce_back_signals(&mut self.back_preview, &signals);
                    self.pending_back_invokes = self.pending_back_invokes.saturating_add(invokes);
                }
            }
        }

        // Consume both key types independently (never `a || b` short-circuit).
        let browser_back =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack));
        let escape =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let key_pressed = browser_back || escape;

        if self.overlay_bridge.ime_back_consumed {
            // Local IME already consumed this Back; drain at most one matching
            // trigger and swallow navigation so Back never pops a page or leaks.

            if self.pending_back_invokes > 0 {
                self.pending_back_invokes -= 1;
            }
            #[cfg(target_os = "android")]
            {
                let mut route = self.viewer_input.borrow_mut();
                if route.back > 0 {
                    route.back -= 1;
                }
            }
            self.execute_back(BackAction::ConsumeBackOnly, ctx);
            return;
        }

        if self.pending_back_invokes > 0 {
            self.pending_back_invokes -= 1;
            self.perform_back(ctx);
            return;
        }

        #[cfg(target_os = "android")]
        let native_consumed = {
            let mut route = self.viewer_input.borrow_mut();
            if route.back > 0 {
                route.back -= 1;
                true
            } else {
                false
            }
        };
        #[cfg(not(target_os = "android"))]
        let native_consumed = false;
        if native_consumed || key_pressed {
            self.perform_back(ctx);
        }
    }
}

impl ControllerApp {
    pub(crate) fn execute_back(&mut self, action: BackAction, ctx: &egui::Context) {
        self.last_back_action = Some(action);
        match action {
            BackAction::ConsumeBackOnly => ctx.request_repaint(),
            BackAction::CloseLeaveConfirm => {
                self.leave_confirm = None;
                self.selectable_link_fallback = None;
                ctx.request_repaint();
            }
            BackAction::CloseDeepLinkConfirm => {
                self.pending_link_switch = None;
                ctx.request_repaint();
            }
            BackAction::CloseSignOutConfirm => {
                self.confirm_sign_out = false;
                ctx.request_repaint();
            }
            BackAction::CloseResetIdentityConfirm => {
                self.confirm_reset_identity = false;
                ctx.request_repaint();
            }
            BackAction::CloseCertDialog => {
                self.close_cert_dialog();
                ctx.request_repaint();
            }
            BackAction::CancelLogin => {
                self.back_override = None;
                self.cancel_auth();
                ctx.request_repaint();
            }
            BackAction::CloseRemoteKeyboard => {
                // Mirror RemoteEditor's own Closed handling: drop Coalesce and
                // keyboard FIFO without sending drafts, close Dialog and release.
                self.typing.clear();
                self.stop_input();
                self.chrome.show();
                ctx.request_repaint();
            }
            BackAction::FilesBack => self.handle_files_back(ctx),
            BackAction::DismissIme => {
                self.overlay_bridge.hide_local_keyboard(ctx);
                ctx.request_repaint();
            }
            BackAction::DismissClipboardOverlay => {
                self.clipboard_back_dismiss();
                self.release_remote_inputs();
                ctx.request_repaint();
            }
            BackAction::CloseViewerSheet => {
                self.viewer.close_sheet();
                self.chrome.show();
                self.release_remote_inputs();
                ctx.request_repaint();
            }
            BackAction::ExitAnnotation => {
                self.exit_annotation();
                ctx.request_repaint();
            }
            BackAction::CancelUnconfirmedGesture => {
                self.release_remote_inputs();
                ctx.request_repaint();
            }
            BackAction::ClearLatched => {
                self.latched.clear();
                ctx.request_repaint();
            }
            BackAction::CancelConnect => {
                self.close_session();
                self.screen = Screen::Device;
                ctx.request_repaint();
            }
            BackAction::ResetZoom => {
                self.viewer.reset_zoom();
                self.chrome.show();
                self.release_remote_inputs();
                ctx.request_repaint();
            }
            BackAction::ShowHud => {
                self.chrome.show();
                ctx.request_repaint();
            }
            BackAction::HideHud => {
                self.chrome.hide();
                self.release_remote_inputs();
                ctx.request_repaint();
            }
            BackAction::CommitSettingsDraft => {
                self.overlay_bridge.pull_java_texts_now(
                    ctx,
                    &mut self.form,
                    &mut self.files_page_state,
                );
                ctx.data_mut(|d| {
                    d.insert_temp(crate::ui::settings::force_commit_draft_id(), true);
                });
                ctx.request_repaint();
            }
            BackAction::CloseSettingsSubpage => {
                self.overlay_bridge.pull_java_texts_now(
                    ctx,
                    &mut self.form,
                    &mut self.files_page_state,
                );
                ctx.data_mut(|d| {
                    d.insert_temp(crate::ui::settings::force_commit_draft_id(), true);
                });
                self.settings_subpage = None;
                ctx.request_repaint();
            }
            BackAction::LeaveSettings => {
                self.stop_input();
                self.settings_subpage = None;
                self.screen = if self.video.is_some() || self.connecting {
                    Screen::Viewer
                } else {
                    Screen::Device
                };
                ctx.request_repaint();
            }
            BackAction::LeaveSubScreen => {
                self.stop_input();
                self.screen = if self.video.is_some() || self.connecting {
                    Screen::Viewer
                } else {
                    Screen::Device
                };
                ctx.request_repaint();
            }
            BackAction::LeaveDeviceDetail => {
                self.pending_link = None;
                self.open = None;
                self.screen = Screen::Devices;
                ctx.request_repaint();
            }
            BackAction::MoveTaskToBack => {
                #[cfg(target_os = "android")]
                {
                    if self.back_bridge.is_none() {
                        self.back_bridge = bridge::Bridge::new(self.native, ctx);
                    }
                    if let Some(bridge) = &self.back_bridge {
                        bridge.move_task_to_back();
                    }
                }
                ctx.request_repaint();
            }
        }
    }

    /// Unified explicit leave/disconnect gate: protects active file transfers
    /// behind the fixed three-option modal, otherwise leaves immediately.
    pub(crate) fn request_leave_session(&mut self, target: LeaveTarget, ctx: &egui::Context) {
        if self
            .file_manager
            .as_ref()
            .is_some_and(|m| m.has_active_tasks())
        {
            self.leave_confirm = Some(target);
            self.leave_confirm_opened_at_frame = ctx.cumulative_frame_nr();
            ctx.request_repaint();
        } else {
            self.perform_leave(target, ctx);
        }
    }

    pub(crate) fn perform_leave(&mut self, target: LeaveTarget, ctx: &egui::Context) {
        self.leave_confirm = None;
        self.back_preview = BackPreview::default();
        self.close_session();
        self.screen = match target {
            LeaveTarget::Device => Screen::Device,
            LeaveTarget::Devices => Screen::Devices,
        };
        ctx.request_repaint();
    }

    pub(crate) fn handle_leave_modal_action(
        &mut self,
        action: LeaveModalAction,
        ctx: &egui::Context,
    ) {
        match action {
            LeaveModalAction::None => {}
            LeaveModalAction::CancelLeave => {
                self.leave_confirm = None;
                ctx.request_repaint();
            }
            LeaveModalAction::ContinueBackground => {
                self.leave_confirm = None;
                self.release_remote_inputs();
                self.chrome.show();
                self.screen = Screen::Device;
                ctx.request_repaint();
            }
            LeaveModalAction::CancelTransfersAndExit => {
                let target = self.leave_confirm.take().unwrap_or_default();
                if let Some(manager) = &self.file_manager {
                    manager.cancel_active_tasks();
                }
                self.perform_leave(target, ctx);
            }
        }
    }

    /// Keep the Android OnBackInvoked registration and priority aligned with
    /// foreground/focus and modal/sheet overlay state. Idempotent via cache.
    pub(crate) fn sync_back_bridge(&mut self, ctx: &egui::Context) {
        let overlay = self.leave_confirm.is_some()
            || self.pending_link_switch.is_some()
            || self.selectable_link_fallback.is_some()
            || self.viewer.has_open_sheet()
            || (self.screen == Screen::Files && self.files_page_state.has_open_layer())
            || (self.screen == Screen::SignIn
                && (self.confirm_reset_identity || self.cert_dialog_open))
            || (self.screen == Screen::Devices
                && (self.confirm_sign_out || self.cert_dialog_open || self.confirm_reset_identity));
        let enabled = self.window_focused;
        #[cfg(target_os = "android")]
        {
            if self.back_bridge.is_none() {
                self.back_bridge = bridge::Bridge::new(self.native, ctx);
            }
            if let Some(bridge) = &mut self.back_bridge {
                bridge.configure(enabled, overlay);
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = (enabled, overlay, ctx);
    }
}

#[cfg(target_os = "android")]
pub(crate) use bridge::Bridge as AndroidBackBridge;

#[cfg(target_os = "android")]
static BACK_WAKE_CTX: std::sync::OnceLock<std::sync::Mutex<Option<egui::Context>>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn back_wake_ctx_slot() -> &'static std::sync::Mutex<Option<egui::Context>> {
    BACK_WAKE_CTX.get_or_init(|| std::sync::Mutex::new(None))
}

/// JNI entry point called by `BackBridge.nativeWake()` from any Java callback
/// thread. Clones the `egui::Context` out from under the lock before requesting
/// a repaint so no lock is held across repaint scheduling.
#[cfg(target_os = "android")]
#[jni::jni_mangle("cool.cnb.yonder.BackBridge", "nativeWake")]
pub fn native_wake<'local>(_env: jni::EnvUnowned<'local>, _this: jni::objects::JObject<'local>) {
    let ctx = back_wake_ctx_slot()
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().cloned());
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

#[cfg(target_os = "android")]
pub(crate) mod bridge {
    use super::*;
    use crate::intent::Native;
    use jni::objects::{Global, JClass, JObject, JString, JValue};
    use jni::refs::Reference as _;
    use jni::{JavaVM, jni_sig, jni_str};

    pub(crate) struct Bridge {
        vm: JavaVM,
        object: Global<JObject<'static>>,
        // Keep the dex class loader strongly referenced so classes stay loaded.
        _loader: Global<JObject<'static>>,
        last_config: Option<(bool, bool)>,
    }

    impl Bridge {
        pub(crate) fn new(native: Native, ctx: &egui::Context) -> Option<Self> {
            if native.vm.is_null() || native.activity.is_null() {
                return None;
            }
            if let Ok(mut slot) = back_wake_ctx_slot().lock() {
                *slot = Some(ctx.clone());
            }
            // SAFETY: pointers come from the live NativeActivity owned by the app.
            let vm = unsafe { JavaVM::from_raw(native.vm.cast()) };
            let (loader, instance) = vm
                .attach_current_thread(|env| -> jni::errors::Result<_> {
                    let activity = unsafe { JObject::from_raw(env, native.activity.cast()) };
                    let fqcn = concat!(env!("ANDROID_PACKAGE"), ".BackBridge");
                    // Prefer the app PathClassLoader so BackBridge.nativeWake resolves
                    // against libfarwing_android.so and Back wakes Rust immediately.
                    let (loader, class) = match crate::intent::load_app_class(env, &activity, fqcn)
                    {
                        Some((cls, loader)) => (loader, cls),
                        None => {
                            let dex = env.byte_array_from_slice(include_bytes!(concat!(
                                env!("OUT_DIR"),
                                "/classes.dex"
                            )))?;
                            let bytes = env
                                .call_static_method(
                                    jni_str!("java/nio/ByteBuffer"),
                                    jni_str!("wrap"),
                                    jni_sig!("([B)Ljava/nio/ByteBuffer;"),
                                    &[JValue::Object(&dex)],
                                )?
                                .l()?;
                            let parent = env
                                .call_method(
                                    &activity,
                                    jni_str!("getClassLoader"),
                                    jni_sig!("()Ljava/lang/ClassLoader;"),
                                    &[],
                                )?
                                .l()?;
                            let loader = env.new_object(
                                jni_str!("dalvik/system/InMemoryDexClassLoader"),
                                jni_sig!("(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V"),
                                &[JValue::Object(&bytes), JValue::Object(&parent)],
                            )?;
                            let name = env.new_string(fqcn)?;
                            let class_obj = env
                                .call_method(
                                    &loader,
                                    jni_str!("loadClass"),
                                    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
                                    &[JValue::Object(&name)],
                                )?
                                .l()?;
                            let class = env.cast_local::<JClass>(class_obj)?;
                            (loader, class)
                        }
                    };
                    // Bind nativeWake explicitly (libfarwing_android.so is dlopen'd
                    // by android-activity, so Java_* name lookup never finds it).
                    let _ = unsafe {
                        env.register_native_methods(
                            &class,
                            &[jni::NativeMethod::from_raw_parts(
                                jni_str!("nativeWake"),
                                jni_str!("()V"),
                                super::native_wake as *mut std::ffi::c_void,
                            )],
                        )
                    };
                    let instance = env.new_object(
                        &class,
                        jni_sig!("(Landroid/app/Activity;)V"),
                        &[JValue::Object(&activity)],
                    )?;
                    let loader_g = env.new_global_ref(&loader)?;
                    let instance_g = env.new_global_ref(instance)?;
                    Ok((loader_g, instance_g))
                })
                .map_err(|e| {
                    log::warn!("create BackBridge bridge failed: {e}");
                    e
                })
                .ok()?;
            Some(Self {
                vm,
                object: instance,
                _loader: loader,
                last_config: None,
            })
        }

        fn clear_jni(&self) {
            let _ = self.vm.attach_current_thread(
                |env: &mut jni::Env<'_>| -> jni::errors::Result<()> {
                    if env.exception_check() {
                        env.exception_clear();
                    }
                    Ok(())
                },
            );
        }

        pub(crate) fn configure(&mut self, enabled: bool, overlay: bool) {
            if self.last_config == Some((enabled, overlay)) {
                return;
            }
            let res = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("configure"),
                        jni_sig!("(ZZ)V"),
                        &[JValue::Bool(enabled.into()), JValue::Bool(overlay.into())],
                    )?;
                    Ok(())
                });
            match res {
                Ok(()) => self.last_config = Some((enabled, overlay)),
                Err(e) => {
                    log::warn!("BackBridge.configure failed: {e}");
                    self.clear_jni();
                }
            }
        }

        pub(crate) fn poll(&self) -> String {
            self.vm
                .attach_current_thread(|env| -> jni::errors::Result<String> {
                    let value = env
                        .call_method(
                            self.object.as_obj(),
                            jni_str!("poll"),
                            jni_sig!("()Ljava/lang/String;"),
                            &[],
                        )?
                        .l()?;
                    if value.is_null() {
                        return Ok(String::new());
                    }
                    Ok(env.cast_local::<JString>(value)?.try_to_string(env)?)
                })
                .unwrap_or_else(|e| {
                    log::warn!("BackBridge.poll failed: {e}");
                    self.clear_jni();
                    String::new()
                })
        }

        pub(crate) fn move_task_to_back(&self) {
            let res = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("moveTaskToBack"),
                        jni_sig!("()V"),
                        &[],
                    )?;
                    Ok(())
                });
            if res.is_err() {
                self.clear_jni();
            }
        }
    }

    impl Drop for Bridge {
        fn drop(&mut self) {
            let _ = self
                .vm
                .attach_current_thread(|env| -> jni::errors::Result<()> {
                    env.call_method(
                        self.object.as_obj(),
                        jni_str!("release"),
                        jni_sig!("()V"),
                        &[],
                    )?;
                    Ok(())
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compute(s: &BackState) -> BackAction {
        let first = compute_back(s);
        assert_eq!(
            compute_back(s),
            first,
            "compute_back must be pure/idempotent"
        );
        first
    }

    fn viewer_base() -> BackState {
        BackState {
            screen: Screen::Viewer,
            hud_visible: true,
            ..Default::default()
        }
    }

    #[test]
    fn compute_back_positive_cases_cover_every_branch() {
        let cases = vec![
            (
                BackState {
                    back_override: Some(BackAction::ShowHud),
                    ime_back_consumed: true,
                    leave_confirm_open: true,
                    ..viewer_base()
                },
                BackAction::ShowHud,
            ),
            (
                BackState {
                    ime_back_consumed: true,
                    ..viewer_base()
                },
                BackAction::ConsumeBackOnly,
            ),
            (
                BackState {
                    leave_confirm_open: true,
                    ..viewer_base()
                },
                BackAction::CloseLeaveConfirm,
            ),
            (
                BackState {
                    screen: Screen::Devices,
                    sign_out_confirm_open: true,
                    ..Default::default()
                },
                BackAction::CloseSignOutConfirm,
            ),
            (
                BackState {
                    reset_identity_confirm_open: true,
                    ..Default::default()
                },
                BackAction::CloseResetIdentityConfirm,
            ),
            (
                BackState {
                    cert_dialog_open: true,
                    ..Default::default()
                },
                BackAction::CloseCertDialog,
            ),
            (
                BackState {
                    screen: Screen::SignIn,
                    auth_busy: true,
                    ..Default::default()
                },
                BackAction::CancelLogin,
            ),
            (
                BackState {
                    remote_editor_open: true,
                    ..viewer_base()
                },
                BackAction::CloseRemoteKeyboard,
            ),
            (
                BackState {
                    screen: Screen::Files,
                    files_has_open_layer: true,
                    ime_visible: true,
                    ..Default::default()
                },
                BackAction::FilesBack,
            ),
            (
                BackState {
                    screen: Screen::Files,
                    ime_visible: true,
                    ..Default::default()
                },
                BackAction::DismissIme,
            ),
            (
                BackState {
                    ime_visible: true,
                    ..viewer_base()
                },
                BackAction::DismissIme,
            ),
            (
                BackState {
                    screen: Screen::Files,
                    ..Default::default()
                },
                BackAction::FilesBack,
            ),
            (
                BackState {
                    clipboard_overlay: true,
                    ..viewer_base()
                },
                BackAction::DismissClipboardOverlay,
            ),
            (
                BackState {
                    viewer_sheet_open: true,
                    ..viewer_base()
                },
                BackAction::CloseViewerSheet,
            ),
            (
                BackState {
                    annotation_open: true,
                    ..viewer_base()
                },
                BackAction::ExitAnnotation,
            ),
            (
                BackState {
                    gesture_unconfirmed: true,
                    ..viewer_base()
                },
                BackAction::CancelUnconfirmedGesture,
            ),
            (
                BackState {
                    latched_active: true,
                    ..viewer_base()
                },
                BackAction::ClearLatched,
            ),
            (
                BackState {
                    connecting: true,
                    hud_visible: false,
                    ..viewer_base()
                },
                BackAction::CancelConnect,
            ),
            (
                BackState {
                    zoomed: true,
                    hud_visible: false,
                    ..viewer_base()
                },
                BackAction::ResetZoom,
            ),
            (
                BackState {
                    hud_visible: false,
                    ..viewer_base()
                },
                BackAction::ShowHud,
            ),
            (viewer_base(), BackAction::HideHud),
            (
                BackState {
                    screen: Screen::ViewingSettings,
                    settings_draft_open: true,
                    settings_subpage_open: true,
                    ..Default::default()
                },
                BackAction::CommitSettingsDraft,
            ),
            (
                BackState {
                    screen: Screen::ViewingSettings,
                    settings_subpage_open: true,
                    ..Default::default()
                },
                BackAction::CloseSettingsSubpage,
            ),
            (
                BackState {
                    screen: Screen::ViewingSettings,
                    ..Default::default()
                },
                BackAction::LeaveSettings,
            ),
            (
                BackState {
                    screen: Screen::Audio,
                    ..Default::default()
                },
                BackAction::LeaveSubScreen,
            ),
            (
                BackState {
                    screen: Screen::Screens,
                    ..Default::default()
                },
                BackAction::LeaveSubScreen,
            ),
            (
                BackState {
                    screen: Screen::DisplayTools,
                    ..Default::default()
                },
                BackAction::LeaveSubScreen,
            ),
            (
                BackState {
                    screen: Screen::Device,
                    ..Default::default()
                },
                BackAction::LeaveDeviceDetail,
            ),
            (
                BackState {
                    screen: Screen::Devices,
                    ..Default::default()
                },
                BackAction::MoveTaskToBack,
            ),
            (BackState::default(), BackAction::MoveTaskToBack),
        ];
        for (state, expected) in cases {
            assert_eq!(compute(&state), expected, "case {state:?}");
        }
    }

    #[test]
    fn compute_back_adjacent_and_cross_layer_suppression() {
        // ime_back_consumed beats leave confirm, modals, auth busy and IME.
        let s = BackState {
            ime_back_consumed: true,
            leave_confirm_open: true,
            cert_dialog_open: true,
            auth_busy: true,
            ime_visible: true,
            screen: Screen::SignIn,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::ConsumeBackOnly);

        // leave_confirm beats remote editor and settings layers.
        let s = BackState {
            leave_confirm_open: true,
            remote_editor_open: true,
            screen: Screen::ViewingSettings,
            settings_draft_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CloseLeaveConfirm);

        // A1 relative chain on SignIn: reset -> cert -> cancel login -> MoveTaskToBack.
        let mut s = BackState {
            screen: Screen::SignIn,
            reset_identity_confirm_open: true,
            cert_dialog_open: true,
            auth_busy: true,
            ime_visible: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CloseResetIdentityConfirm);
        s.reset_identity_confirm_open = false;
        assert_eq!(compute(&s), BackAction::CloseCertDialog);
        s.cert_dialog_open = false;
        assert_eq!(compute(&s), BackAction::CancelLogin);
        s.auth_busy = false;
        assert_eq!(compute(&s), BackAction::DismissIme);
        s.ime_visible = false;
        assert_eq!(compute(&s), BackAction::MoveTaskToBack);

        // Devices keeps confirm_sign_out first and never maps busy to CancelLogin.
        let s = BackState {
            screen: Screen::Devices,
            sign_out_confirm_open: true,
            cert_dialog_open: true,
            reset_identity_confirm_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CloseSignOutConfirm);
        let s = BackState {
            screen: Screen::Devices,
            auth_busy: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::MoveTaskToBack);

        // IME visibility suppresses non-Files viewer/settings layers, but Files
        // open form layers are handled by FilesBack which also cancels IME.
        let s = BackState {
            ime_visible: true,
            viewer_sheet_open: true,
            ..viewer_base()
        };
        assert_eq!(compute(&s), BackAction::DismissIme);
        let s = BackState {
            screen: Screen::ViewingSettings,
            ime_visible: true,
            settings_draft_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::DismissIme);
        let s = BackState {
            screen: Screen::Viewer,
            files_has_open_layer: true,
            viewer_sheet_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CloseViewerSheet);

        // Viewer chain: clipboard > sheet > annotation > gesture > latched >
        // connecting > zoom > HUD.
        let chain = [
            BackState {
                clipboard_overlay: true,
                viewer_sheet_open: true,
                ..viewer_base()
            },
            BackState {
                viewer_sheet_open: true,
                annotation_open: true,
                ..viewer_base()
            },
            BackState {
                annotation_open: true,
                gesture_unconfirmed: true,
                ..viewer_base()
            },
            BackState {
                gesture_unconfirmed: true,
                latched_active: true,
                ..viewer_base()
            },
            BackState {
                latched_active: true,
                connecting: true,
                ..viewer_base()
            },
            BackState {
                connecting: true,
                zoomed: true,
                hud_visible: false,
                ..viewer_base()
            },
            BackState {
                zoomed: true,
                hud_visible: false,
                ..viewer_base()
            },
            BackState {
                hud_visible: false,
                ..viewer_base()
            },
            viewer_base(),
        ];
        let expected = [
            BackAction::DismissClipboardOverlay,
            BackAction::CloseViewerSheet,
            BackAction::ExitAnnotation,
            BackAction::CancelUnconfirmedGesture,
            BackAction::ClearLatched,
            BackAction::CancelConnect,
            BackAction::ResetZoom,
            BackAction::ShowHud,
            BackAction::HideHud,
        ];
        for (s, want) in chain.iter().zip(expected) {
            assert_eq!(compute(s), want, "{s:?}");
        }

        // Settings order: draft > subpage > leave settings.
        let s = BackState {
            screen: Screen::ViewingSettings,
            settings_draft_open: true,
            settings_subpage_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CommitSettingsDraft);
        let s = BackState {
            screen: Screen::ViewingSettings,
            settings_subpage_open: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::CloseSettingsSubpage);

        // device_screen action.back uses LeaveDeviceDetail; connect cancel keeps open.
        let s = BackState {
            screen: Screen::Device,
            connecting: true,
            latched_active: true,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::ClearLatched);
        let s = BackState {
            screen: Screen::Device,
            ..Default::default()
        };
        assert_eq!(compute(&s), BackAction::LeaveDeviceDetail);
    }
}

#[cfg(test)]
mod back_protocol_tests {
    use super::*;

    #[test]
    fn parse_back_batch_accepts_protocol_and_tolerates_bad_lines() {
        let raw = "s:0\np:250:1\np:500:0\np:2500:1\np:-1:0\np:abc:0\np:100:9\ns:3\ns:x\nunknown\n\nc\r\ni\n";
        let signals = parse_back_batch(raw);
        assert_eq!(
            signals,
            vec![
                BackSignal::Start { edge: 0 },
                BackSignal::Progress {
                    permille: 250,
                    edge: 1
                },
                BackSignal::Progress {
                    permille: 500,
                    edge: 0
                },
                BackSignal::Progress {
                    permille: 1000,
                    edge: 1
                },
                BackSignal::Cancel,
                BackSignal::Invoke,
            ]
        );
        assert!(parse_back_batch("").is_empty());
        assert!(parse_back_batch("\n\r\n").is_empty());
        assert_eq!(parse_back_batch("s:1\r\np:10:1\r\n").len(), 2);
    }

    #[test]
    fn reduce_back_signals_cancel_invokes_and_progress_rules() {
        let mut preview = BackPreview::default();
        // Start + multiple Progress converge to last progress, zero invokes.
        let batch = parse_back_batch("s:1\np:200:1\np:735:1\n");
        assert_eq!(reduce_back_signals(&mut preview, &batch), 0);
        assert!(preview.active);
        assert!((preview.progress - 0.735).abs() < 1e-5);
        assert_eq!(preview.edge, 1);

        // Cancel resets preview and executes zero Backs.
        let cancel = parse_back_batch("c");
        assert_eq!(reduce_back_signals(&mut preview, &cancel), 0);
        assert_eq!(preview, BackPreview::default());

        // Full Start -> Progress -> Cancel across separate frames: 0 executions.
        assert_eq!(
            reduce_back_signals(&mut preview, &parse_back_batch("s:0")), // returns 0 below
            0
        );
        assert_eq!(
            reduce_back_signals(&mut preview, &parse_back_batch("p:480:0")),
            0
        );
        assert!(preview.active && preview.progress > 0.0);
        assert_eq!(reduce_back_signals(&mut preview, &parse_back_batch("c")), 0);
        assert_eq!(preview, BackPreview::default());

        // Bare API 33 "i" invokes exactly once and clears any in-flight preview.
        preview.active = true;
        preview.progress = 0.4;
        assert_eq!(reduce_back_signals(&mut preview, &parse_back_batch("i")), 1);
        assert_eq!(preview, BackPreview::default());

        // Start/Progress followed by Invoke in one batch: still exactly 1.
        assert_eq!(
            reduce_back_signals(&mut preview, &parse_back_batch("s:0\np:300:0\ni")),
            1
        );
        assert_eq!(preview, BackPreview::default());

        // Two queued invokes are both counted (never collapsed into one).
        assert_eq!(
            reduce_back_signals(&mut preview, &parse_back_batch("i\ni")),
            2
        );
    }

    #[test]
    fn leave_modal_buttons_fixed_slots_and_geometry_invariants() {
        for width in [320.0_f32, 360.0, 411.0, 800.0] {
            let content = egui::Rect::from_min_size(
                egui::pos2(20.0, 200.0),
                egui::vec2((width - 66.0).max(200.0), 290.0),
            );
            let rects = leave_modal_button_rects(content);
            for r in &rects {
                assert!(r.height() >= 48.0, "button height {} >= 48", r.height());
                assert!((r.left() - content.left()).abs() < 1e-4);
                assert!((r.width() - content.width()).abs() < 1e-4);
            }
            for pair in rects.windows(2) {
                let gap = pair[1].top() - pair[0].bottom();
                assert!(gap >= 8.0, "vertical gap {gap} >= 8");
            }
            // Relative y slots are constant regardless of screen width.
            for (i, r) in rects.iter().enumerate() {
                let rel_y = r.top() - content.top();
                let base_rel_y = leave_modal_button_rects(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    content.size(),
                ))[i]
                    .top();
                assert!((rel_y - base_rel_y).abs() < 1e-4);
            }
        }
        assert!(!LEAVE_ZH.background.is_empty() && !LEAVE_EN.background.is_empty());
        assert!(!LEAVE_ZH.cancel_transfers.is_empty() && !LEAVE_EN.stay.is_empty());
    }
}

#[cfg(test)]
pub(super) mod app_test_util {
    use super::*;
    use std::sync::atomic::Ordering;

    pub fn make_app(screen: Screen) -> (ControllerApp, egui::Context) {
        let ctx = egui::Context::default();
        crate::ui::theme::configure(&ctx);
        let mut app = ControllerApp::load(None);
        let id = "a2b3c4d5e6f7g2h3";
        app.token = "root-token-keep".to_owned();
        app.open = Some(id.to_owned());
        app.devices = vec![crate::ui::devices::DeviceRow {
            device_id: id.to_owned(),
            status: "online".to_owned(),
            ..Default::default()
        }];
        app.online.store(true, Ordering::Relaxed);
        app.clipboard_dismissed = true;
        app.chrome.show();
        app.screen = screen;
        (app, ctx)
    }

    /// Attach a live video receiver (sender leaked so `upgrade()` stays alive)
    /// and a real texture handle so `close_session` observably clears both.
    pub fn attach_live_video(app: &mut ControllerApp, ctx: &egui::Context) {
        let (tx, rx) = crate::video_output::channel();
        app.video = Some(rx);
        std::mem::forget(tx);
        app.video_texture = Some(ctx.load_texture(
            "w03-test-video",
            egui::ColorImage::filled([16, 9], egui::Color32::GRAY),
            Default::default(),
        ));
        app.video_size = egui::vec2(1920.0, 1080.0);
    }

    pub fn back_key_event() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::BrowserBack,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    pub fn run_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        width: f32,
        events: Vec<egui::Event>,
        mut body: impl FnMut(&mut ControllerApp, &mut egui::Ui),
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 891.0),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| body(app, ui));
        out.textures_delta.clear();
        out
    }

    pub fn press_back(app: &mut ControllerApp, ctx: &egui::Context) {
        let _ = run_frame(app, ctx, 411.0, vec![back_key_event()], |app, ui| {
            app.handle_back(ui.ctx());
        });
    }

    pub fn press_button_pair(pressed: bool, pos: egui::Pos2) -> Vec<egui::Event> {
        let mut v = Vec::new();
        if pressed {
            v.push(egui::Event::PointerMoved(pos));
        }
        v.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        v
    }

    pub fn tap_with(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        width: f32,
        pos: egui::Pos2,
        f: impl Fn(&mut ControllerApp, &mut egui::Ui),
    ) {
        let _ = run_frame(app, ctx, width, press_button_pair(true, pos), |a, u| {
            f(a, u)
        });
        let _ = run_frame(app, ctx, width, press_button_pair(false, pos), |a, u| {
            f(a, u)
        });
        let _ = run_frame(app, ctx, width, vec![egui::Event::PointerGone], |a, u| {
            f(a, u)
        });
    }

    pub fn settings_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        run_frame(app, ctx, 411.0, events, |app, ui| {
            app.handle_back(ui.ctx());
            if app.screen == Screen::ViewingSettings {
                app.settings_screen(ui);
            }
        })
    }

    pub fn modal_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        width: f32,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        app.poll();
        run_frame(app, ctx, width, events, |app, ui| {
            app.handle_back(ui.ctx());
            if app.leave_confirm.is_some() {
                let opened_this_frame =
                    app.leave_confirm_opened_at_frame == ui.ctx().cumulative_frame_nr();
                let action = draw_leave_confirm_modal(ui.ctx(), opened_this_frame);
                app.handle_leave_modal_action(action, ui.ctx());
            }
        })
    }

    pub fn device_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        run_frame(app, ctx, 411.0, events, |app, ui| {
            if app.screen == Screen::Device {
                app.device_screen(ui);
            }
        })
    }

    fn collect_texts(shape: &egui::Shape, label: &str, out: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.job.text == label => {
                out.push(t.visual_bounding_rect().center());
            }
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_texts(s, label, out);
                }
            }
            _ => {}
        }
    }

    pub fn text_centers(frame: &egui::FullOutput, label: &str) -> Vec<egui::Pos2> {
        let mut out = Vec::new();
        for clipped in &frame.shapes {
            collect_texts(&clipped.shape, label, &mut out);
        }
        out
    }

    pub fn any_label_center(frame: &egui::FullOutput, labels: &[&str]) -> egui::Pos2 {
        for label in labels {
            if let Some(p) = text_centers(frame, label).into_iter().next() {
                return p;
            }
        }
        let mut found = Vec::new();
        fn walk(sh: &egui::Shape, out: &mut Vec<String>) {
            match sh {
                egui::Shape::Text(t) => out.push(format!(
                    "{}@{:?}",
                    t.galley.job.text,
                    t.visual_bounding_rect().center()
                )),
                egui::Shape::Vec(v) => {
                    for x in v {
                        walk(x, out);
                    }
                }
                _ => {}
            }
        }
        for c in &frame.shapes {
            walk(&c.shape, &mut found);
        }
        panic!("none of labels {labels:?} found in frame; all texts: {found:?}");
    }

    pub fn unique_text_center(frame: &egui::FullOutput, label: &str) -> egui::Pos2 {
        let all = text_centers(frame, label);
        assert_eq!(
            all.len(),
            1,
            "expected exactly one {label:?} label, got {all:?}"
        );
        all[0]
    }

    pub fn test_manager(tag: &str) -> (std::path::PathBuf, crate::file_transfer::FileManager) {
        let dir = std::env::temp_dir().join(format!("fw-w03-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let wire = std::sync::Arc::new(
            farwing_client_core::features::file_transfer::controller::Transport::default(),
        );
        wire.capabilities(true);
        wire.permit(true);
        let mgr = crate::file_transfer::FileManager::new(wire, dir.clone(), false);
        (dir, mgr)
    }
}

#[cfg(test)]
mod app_back_tests_a {
    use super::app_test_util::*;
    use super::*;
    use crate::back::{BackAction, LeaveTarget};

    fn viewer_layout(
        area: egui::Rect,
        size: egui::Vec2,
        tools: usize,
    ) -> crate::ui::layout::Layout {
        crate::ui::layout::Layout::new(crate::ui::layout::Input {
            area,
            size,
            chrome: true,
            tools,
            sheet: None,
            sheet_height: 0.0,
        })
    }

    fn viewer_frame(
        app: &mut ControllerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        run_frame(app, ctx, 411.0, events, |app, ui| {
            if app.screen == Screen::Viewer {
                app.viewer_screen(ui);
            }
        })
    }

    fn sheet_viewer() -> (ControllerApp, egui::Context, egui::Rect) {
        let (mut app, ctx) = make_app(Screen::Viewer);
        attach_live_video(&mut app, &ctx);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        let layout = viewer_layout(area, app.video_size, 2);
        let _ = viewer_frame(&mut app, &ctx, vec![]);
        let tool = layout.tool(0, 2);
        tap_with(&mut app, &ctx, 411.0, tool.center(), |app, ui| {
            app.viewer_screen(ui);
        });
        assert!(
            app.viewer.has_open_sheet(),
            "tool 0 opened Operations sheet"
        );
        (app, ctx, layout.back.expect("portrait top bar back rect"))
    }

    #[test]
    fn viewer_sheet_bottom_arrow_and_bar_back_share_system_back() {
        // System Back with sheet open: closes only sheet, keeps session.
        let (mut sys_app, sys_ctx, _) = sheet_viewer();
        press_back(&mut sys_app, &sys_ctx);
        assert!(!sys_app.viewer.has_open_sheet());
        assert_eq!(sys_app.screen, Screen::Viewer);
        assert!(sys_app.video.is_some() && sys_app.video_texture.is_some());
        assert_eq!(sys_app.last_back_action, Some(BackAction::CloseViewerSheet));

        // Bar back tap with sheet open: identical outcome via perform_back.
        let (mut bar_app, bar_ctx, bar_rect) = sheet_viewer();
        tap_with(
            &mut bar_app,
            &bar_ctx,
            411.0,
            bar_rect.center(),
            |app, ui| {
                app.viewer_screen(ui);
            },
        );
        assert!(!bar_app.viewer.has_open_sheet());
        assert_eq!(bar_app.screen, sys_app.screen);
        assert_eq!(bar_app.last_back_action, sys_app.last_back_action);
        assert!(bar_app.video.is_some() && bar_app.video_texture.is_some());

        // Bottom tool rail ArrowLeft (texture None) vs system Back: same action.
        for connecting in [false, true] {
            let (mut a, actx) = make_app(Screen::Viewer);
            a.connecting = connecting;
            let (mut b, bctx) = make_app(Screen::Viewer);
            b.connecting = connecting;
            let frame = viewer_frame(&mut b, &bctx, vec![]);
            let labels = text_centers(&frame, "返回");
            assert!(!labels.is_empty(), "bottom ArrowLeft label drawn");
            let pos = labels
                .iter()
                .copied()
                .max_by(|x, y| x.y.total_cmp(&y.y))
                .unwrap();
            press_back(&mut a, &actx);
            tap_with(&mut b, &bctx, 411.0, pos, |app, ui| {
                app.viewer_screen(ui);
            });
            assert_eq!(b.last_back_action, a.last_back_action);
            assert_eq!(b.screen, a.screen);
            assert_eq!(b.chrome.visible(), a.chrome.visible());
            assert_eq!(b.connecting, a.connecting);
            if connecting {
                assert_eq!(b.screen, Screen::Device, "connecting back cancels connect");
            }
        }
    }

    #[test]
    fn viewer_zoom_and_hud_roundtrips_never_disconnect() {
        let (mut app, ctx) = make_app(Screen::Viewer);
        attach_live_video(&mut app, &ctx);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        app.viewer
            .viewport
            .set_zoom(2.0, area.center(), area, app.video_size);
        assert!(app.viewer.viewport.is_zoomed());
        let generation = app.session_generation;

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::ResetZoom));
        assert!(!app.viewer.viewport.is_zoomed());
        assert!(app.chrome.visible());
        assert_eq!(app.screen, Screen::Viewer);

        for _ in 0..4 {
            press_back(&mut app, &ctx);
            assert_eq!(app.last_back_action, Some(BackAction::HideHud));
            assert!(!app.chrome.visible());
            press_back(&mut app, &ctx);
            assert_eq!(app.last_back_action, Some(BackAction::ShowHud));
            assert!(app.chrome.visible());
            assert_eq!(app.screen, Screen::Viewer);
            assert!(app.video.is_some() && app.video_texture.is_some());
        }
        assert_eq!(app.session_generation, generation);
        app.request_leave_session(LeaveTarget::Device, &ctx);
        assert_eq!(app.screen, Screen::Device);
        assert!(app.video.is_none() && app.video_texture.is_none());
    }

    #[test]
    fn settings_header_back_and_system_back_share_subpage_and_draft() {
        // Subpage close: header back vs system Back both close only subpage.
        let (mut a, actx) = make_app(Screen::ViewingSettings);
        a.settings_subpage = Some(crate::ui::settings::Subpage::WeakNetwork);
        let (mut b, bctx) = make_app(Screen::ViewingSettings);
        b.settings_subpage = Some(crate::ui::settings::Subpage::WeakNetwork);
        press_back(&mut a, &actx);
        let _ = settings_frame(&mut b, &bctx, vec![]);
        let frame = settings_frame(&mut b, &bctx, vec![]);
        let back_pos = unique_text_center(&frame, "返回");
        let _ = settings_frame(&mut b, &bctx, press_button_pair(true, back_pos));
        let _ = settings_frame(&mut b, &bctx, press_button_pair(false, back_pos));
        assert_eq!(b.settings_subpage, a.settings_subpage);
        assert_eq!(b.screen, a.screen);
        assert_eq!(a.settings_subpage, None);
        assert_eq!(a.screen, Screen::ViewingSettings);

        // Non-text widget focus never swallows the first Back.
        let (mut focus_app, fctx) = make_app(Screen::ViewingSettings);
        focus_app.settings_subpage = Some(crate::ui::settings::Subpage::Codec);
        fctx.memory_mut(|m| m.request_focus(egui::Id::new("non-text-button-widget")));
        press_back(&mut focus_app, &fctx);
        assert_eq!(
            focus_app.settings_subpage, None,
            "non-text focus did not eat Back"
        );
        assert_eq!(focus_app.screen, Screen::ViewingSettings);

        let (mut audio_app, aud_ctx) = make_app(Screen::Audio);
        aud_ctx.memory_mut(|m| m.request_focus(egui::Id::new("volume-slider-non-text")));
        press_back(&mut audio_app, &aud_ctx);
        assert_eq!(audio_app.last_back_action, Some(BackAction::LeaveSubScreen));
        assert_eq!(audio_app.screen, Screen::Device);
    }

    #[test]
    fn ime_back_consumed_swallows_once_across_pages_without_leaking() {
        for screen in [
            Screen::Viewer,
            Screen::Files,
            Screen::Device,
            Screen::ViewingSettings,
            Screen::SignIn,
        ] {
            let (mut app, ctx) = make_app(screen);
            if screen == Screen::Viewer {
                attach_live_video(&mut app, &ctx);
                app.latched.toggle(crate::ui::keys::usage::ALT_LEFT);
            }
            if screen == Screen::SignIn {
                app.busy = true;
                app.auth_cancel = Some(tokio_util::sync::CancellationToken::new());
            }
            let screen_before = app.screen;
            let gen_before = app.session_generation;

            // Frame A: IME consumed this Back; native BrowserBack same frame.
            let _ = run_frame(&mut app, &ctx, 411.0, vec![back_key_event()], |app, ui| {
                app.overlay_bridge.ime_back_consumed = true;
                app.handle_back(ui.ctx());
            });
            assert_eq!(
                app.last_back_action,
                Some(BackAction::ConsumeBackOnly),
                "ime_back_consumed must win on {screen:?}"
            );
            assert_eq!(app.screen, screen_before, "{screen:?} did not navigate");
            assert_eq!(
                app.session_generation, gen_before,
                "{screen:?} session kept"
            );
            if screen == Screen::Viewer {
                assert!(
                    app.latched
                        .usages()
                        .contains(&crate::ui::keys::usage::ALT_LEFT)
                );
                assert!(app.video.is_some());
            }
            if screen == Screen::SignIn {
                assert!(app.busy, "login busy not cancelled by IME-consumed Back");
            }

            // Frame B: per-frame reset (`begin_frame_state`) clears flag -> nothing happens.
            app.last_back_action = None;
            app.overlay_bridge.ime_back_consumed = false;
            let _ = run_frame(&mut app, &ctx, 411.0, vec![], |app, ui| {
                assert!(!app.overlay_bridge.ime_back_consumed);
                app.handle_back(ui.ctx());
            });
            assert_eq!(app.last_back_action, None, "no leaked Back on {screen:?}");
            assert_eq!(app.screen, screen_before);

            // Frame C: a genuine subsequent Back still works normally.
            press_back(&mut app, &ctx);
            assert_ne!(app.last_back_action, Some(BackAction::ConsumeBackOnly));
            assert_ne!(app.last_back_action, None);
        }
    }
}

#[cfg(test)]
mod app_back_tests_b {
    use super::app_test_util::*;
    use super::*;
    use crate::back::{
        BackAction, LeaveTarget, draw_leave_confirm_modal, leave_modal_button_rects, leave_text,
    };
    use farwing_client_core::features::file_transfer::state::TaskState;

    fn tap_modal_button(app: &mut ControllerApp, ctx: &egui::Context, width: f32, pos: egui::Pos2) {
        let _ = modal_frame(app, ctx, width, press_button_pair(true, pos));
        let _ = modal_frame(app, ctx, width, press_button_pair(false, pos));
        let _ = modal_frame(app, ctx, width, vec![egui::Event::PointerGone]);
    }

    #[test]
    fn active_transfer_modal_geometry_three_choices_and_background_bar() {
        let (mut app, ctx) = make_app(Screen::Files);
        attach_live_video(&mut app, &ctx);
        app.files_return = Screen::Device;
        let (dir, mgr) = test_manager("modal-life");
        let k_q = mgr.insert_test_task_for_back(TaskState::Queued);
        let k_r = mgr.insert_test_task_for_back(TaskState::Running);
        let k_p = mgr.insert_test_task_for_back(TaskState::Paused);
        app.file_manager = Some(mgr.clone());
        let generation = app.session_generation;

        // Files Back with no page layer routes through request_leave_session gate.
        press_back(&mut app, &ctx);
        assert_eq!(app.leave_confirm, Some(LeaveTarget::Device));
        assert_eq!(app.screen, Screen::Files);
        assert_eq!(app.session_generation, generation);
        assert!(mgr.has_active_tasks() && app.video.is_some());

        // Button label centers & pure slot rects geometry across widths and frames.
        let _ = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let frame1 = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let t = leave_text();
        let labels_bg = [t.background, "Continue in background", "继续后台"];
        let labels_cancel = [
            t.cancel_transfers,
            "Cancel transfers & exit",
            "取消传输并退出",
        ];
        let labels_stay = [t.stay, "Stay", "取消离开"];
        let p_bg = any_label_center(&frame1, &labels_bg);
        let p_cancel = any_label_center(&frame1, &labels_cancel);
        let p_stay = any_label_center(&frame1, &labels_stay);
        assert!(
            (p_cancel.y - p_bg.y - 64.0).abs() < 1.0,
            "pitch 52+12: {p_bg:?} {p_cancel:?}"
        );
        assert!((p_stay.y - p_cancel.y - 64.0).abs() < 1.0);
        assert!((p_bg.x - p_stay.x).abs() < 1.0, "aligned in one column");

        let frame2 = modal_frame(&mut app, &ctx, 411.0, vec![]);
        assert_eq!(any_label_center(&frame2, &labels_bg).y, p_bg.y);
        assert_eq!(any_label_center(&frame2, &labels_stay).y, p_stay.y);
        let frame_narrow = modal_frame(&mut app, &ctx, 340.0, vec![]);
        assert_eq!(
            any_label_center(&frame_narrow, &labels_bg).y,
            p_bg.y,
            "same screen height + different width keeps button y fixed"
        );
        // Pure slot helper matches actual 64px pitch and >=48 height / >=8 gap.
        let rects = leave_modal_button_rects(egui::Rect::from_min_size(
            egui::pos2(p_bg.x - 100.0, p_bg.y - 130.0),
            egui::vec2(200.0, 290.0),
        ));
        assert!(rects.iter().all(|r| r.height() >= 48.0));
        assert!(rects[1].top() - rects[0].bottom() >= 8.0);

        // 1) "取消离开" via real tap: only closes modal, nothing else changes.
        tap_modal_button(&mut app, &ctx, 411.0, p_stay);
        assert_eq!(app.leave_confirm, None);
        assert_eq!(app.screen, Screen::Files);
        assert_eq!(app.session_generation, generation);
        assert!(app.file_manager.is_some() && app.video.is_some());
        assert!(
            mgr.test_task_state_for_back(&k_q) == Some(TaskState::Queued),
            "task state mismatch"
        );
        assert!(
            mgr.test_task_state_for_back(&k_r) == Some(TaskState::Running),
            "task state mismatch"
        );
        assert!(
            mgr.test_task_state_for_back(&k_p) == Some(TaskState::Paused),
            "task state mismatch"
        );

        // Modal Back only closes modal; backdrop click only cancels leave too.
        app.request_leave_session(LeaveTarget::Device, &ctx);
        assert!(app.leave_confirm.is_some());
        let _ = modal_frame(&mut app, &ctx, 411.0, vec![]);
        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::CloseLeaveConfirm));
        assert_eq!(app.leave_confirm, None);
        assert!(mgr.has_active_tasks());
        app.request_leave_session(LeaveTarget::Device, &ctx);
        let _ = modal_frame(&mut app, &ctx, 411.0, vec![]);
        tap_modal_button(&mut app, &ctx, 411.0, egui::pos2(3.0, 3.0));
        assert_eq!(app.leave_confirm, None, "backdrop click cancelled leave");
        assert!(mgr.has_active_tasks() && app.file_manager.is_some());

        // 2) "继续后台" via real tap: Device page, session/file_manager/video/tasks kept.
        app.request_leave_session(LeaveTarget::Device, &ctx);
        let _ = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let f = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let bg_pos = any_label_center(&f, &labels_bg);
        tap_modal_button(&mut app, &ctx, 411.0, bg_pos);
        assert_eq!(app.leave_confirm, None);
        assert_eq!(app.screen, Screen::Device);
        assert!(app.file_manager.is_some() && app.video.is_some());
        assert!(
            mgr.has_active_tasks(),
            "ContinueBackground never cancels tasks"
        );
        assert!(
            mgr.test_task_state_for_back(&k_q) == Some(TaskState::Queued),
            "task state mismatch"
        );
        assert_eq!(app.session_generation, generation);

        // Device page draws persistent bar; poll() and Back to MoveTaskToBack never close session.
        let _ = device_frame(&mut app, &ctx, vec![]);
        let bar1 = device_frame(&mut app, &ctx, vec![]);
        let ret_labels = ["返回会话", "Back to session"];
        let disc_labels = ["断开会话", "Disconnect session"];
        let ret_pos = any_label_center(&bar1, &ret_labels);
        let disc_pos = any_label_center(&bar1, &disc_labels);
        let bar2 = device_frame(&mut app, &ctx, vec![]);
        assert_eq!(any_label_center(&bar2, &ret_labels), ret_pos);
        assert_eq!(any_label_center(&bar2, &disc_labels), disc_pos);

        press_back(&mut app, &ctx); // LeaveDeviceDetail -> Devices, keeps background session.
        assert_eq!(app.last_back_action, Some(BackAction::LeaveDeviceDetail));
        assert_eq!(app.screen, Screen::Devices);
        assert!(app.file_manager.is_some() && app.video.is_some() && mgr.has_active_tasks());
        press_back(&mut app, &ctx); // Root MoveTaskToBack, still keeps session.
        assert_eq!(app.last_back_action, Some(BackAction::MoveTaskToBack));
        assert_eq!(app.screen, Screen::Devices);
        assert_eq!(app.token, "root-token-keep");
        assert!(app.file_manager.is_some() && app.video.is_some() && mgr.has_active_tasks());
        assert_eq!(app.session_generation, generation);

        // Device bar "返回会话" returns to Viewer when video exists; session intact.
        app.open = Some("a2b3c4d5e6f7g2h3".to_owned());
        app.screen = Screen::Device;
        let _ = device_frame(&mut app, &ctx, vec![]);
        tap_with(&mut app, &ctx, 411.0, ret_pos, |app, ui| {
            if app.screen == Screen::Device {
                app.device_screen(ui);
            }
        });
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.file_manager.is_some() && app.video.is_some() && mgr.has_active_tasks());
        assert_eq!(app.session_generation, generation);

        // Device bar "断开会话" goes through request_leave_session (modal with active tasks).
        app.open = Some("a2b3c4d5e6f7g2h3".to_owned());
        app.screen = Screen::Device;
        let _ = device_frame(&mut app, &ctx, vec![]);
        tap_with(&mut app, &ctx, 411.0, disc_pos, |app, ui| {
            if app.screen == Screen::Device {
                app.device_screen(ui);
            }
        });
        assert_eq!(app.leave_confirm, Some(LeaveTarget::Device));
        assert!(app.file_manager.is_some() && app.video.is_some());
        app.handle_leave_modal_action(LeaveModalAction::CancelLeave, &ctx);
        assert_eq!(app.leave_confirm, None);

        // 3) "取消传输并退出" via real tap: cancels active tasks then closes session.
        app.request_leave_session(LeaveTarget::Device, &ctx);
        let _ = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let f3 = modal_frame(&mut app, &ctx, 411.0, vec![]);
        let cancel_pos = any_label_center(&f3, &labels_cancel);
        tap_modal_button(&mut app, &ctx, 411.0, cancel_pos);
        assert_eq!(app.leave_confirm, None);
        assert_eq!(app.screen, Screen::Device);
        assert!(
            app.file_manager.is_none(),
            "cancel+exit dropped FileManager"
        );
        assert!(app.transport.is_none());
        assert!(app.video.is_none());
        assert!(!mgr.has_active_tasks(), "all active tasks cancelled");
        assert!(
            mgr.test_task_state_for_back(&k_q) == Some(TaskState::Cancelled),
            "task state mismatch"
        );
        assert!(
            mgr.test_task_state_for_back(&k_r) == Some(TaskState::Cancelled),
            "task state mismatch"
        );
        assert!(
            mgr.test_task_state_for_back(&k_p) == Some(TaskState::Cancelled),
            "task state mismatch"
        );
        assert_eq!(app.session_generation, generation.wrapping_add(1));

        mgr.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_leave_without_active_tasks_leaves_immediately_without_modal() {
        let (mut app, ctx) = make_app(Screen::Viewer);
        attach_live_video(&mut app, &ctx);
        let (dir, mgr) = test_manager("no-active");
        // Finished tasks do NOT trigger the confirmation modal.
        let done = mgr.insert_test_task_for_back(TaskState::Done);
        app.file_manager = Some(mgr.clone());
        let generation = app.session_generation;
        app.request_leave_session(LeaveTarget::Device, &ctx);
        assert_eq!(
            app.leave_confirm, None,
            "no modal when only finished tasks exist"
        );
        assert_eq!(app.screen, Screen::Device);
        assert!(app.file_manager.is_none() && app.video.is_none());
        assert_eq!(app.session_generation, generation.wrapping_add(1));
        assert!(
            mgr.test_task_state_for_back(&done) == Some(TaskState::Done),
            "task state mismatch"
        );
        mgr.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn operations_sheet_fixed_leave_button_triggers_request_leave_session() {
        let (mut app, ctx) = make_app(Screen::Viewer);
        attach_live_video(&mut app, &ctx);
        let (dir, mgr) = test_manager("ops-leave");
        let _k = mgr.insert_test_task_for_back(TaskState::Queued);
        app.file_manager = Some(mgr.clone());
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        let layout = crate::ui::layout::Layout::new(crate::ui::layout::Input {
            area,
            size: app.video_size,
            chrome: true,
            tools: 2,
            sheet: None,
            sheet_height: 0.0,
        });
        let _ = run_frame(&mut app, &ctx, 411.0, vec![], |app, ui| {
            app.viewer_screen(ui)
        });
        tap_with(
            &mut app,
            &ctx,
            411.0,
            layout.tool(0, 2).center(),
            |app, ui| app.viewer_screen(ui),
        );
        assert!(app.viewer.has_open_sheet());
        let frame = run_frame(&mut app, &ctx, 411.0, vec![], |app, ui| {
            app.viewer_screen(ui);
        });
        let leave_pos = any_label_center(&frame, &["断开连接", "Disconnect session"]);
        // Tap explicit sheet leave button -> active transfer guard opens modal,
        // never disconnects directly.
        tap_with(&mut app, &ctx, 411.0, leave_pos, |app, ui| {
            if app.screen == Screen::Viewer {
                app.viewer_screen(ui);
            }
        });
        assert_eq!(app.leave_confirm, Some(LeaveTarget::Device));
        assert!(app.video.is_some() && app.file_manager.is_some());
        assert!(mgr.has_active_tasks());
        assert_eq!(app.session_generation, 0);

        app.handle_leave_modal_action(LeaveModalAction::CancelLeave, &ctx);
        mgr.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leave_modal_enum_handler_maps_each_option_cleanly() {
        let ctx = egui::Context::default();
        let (mut app, _) = make_app(Screen::Viewer);
        app.leave_confirm = Some(LeaveTarget::Devices);
        app.handle_leave_modal_action(LeaveModalAction::None, &ctx);
        assert_eq!(app.leave_confirm, Some(LeaveTarget::Devices));
        app.handle_leave_modal_action(LeaveModalAction::CancelLeave, &ctx);
        assert_eq!(app.leave_confirm, None);
    }
}

#[cfg(test)]
mod app_back_tests_c {
    use super::app_test_util::*;
    use super::*;
    use crate::back::{
        BackAction, BackPreview, LeaveTarget, parse_back_batch, reduce_back_signals,
    };

    #[test]
    fn root_pages_move_task_to_back_keep_screen_and_token() {
        for screen in [Screen::SignIn, Screen::Devices] {
            let (mut app, ctx) = make_app(screen);
            press_back(&mut app, &ctx);
            assert_eq!(app.last_back_action, Some(BackAction::MoveTaskToBack));
            assert_eq!(app.screen, screen);
            assert_eq!(app.token, "root-token-keep");
            assert!(app.leave_confirm.is_none());
            // Non-short-circuit key handling: Escape alone also triggers one Back.
            let _ = run_frame(
                &mut app,
                &ctx,
                411.0,
                vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                |app, ui| app.handle_back(ui.ctx()),
            );
            assert_eq!(app.last_back_action, Some(BackAction::MoveTaskToBack));
            assert_eq!(app.screen, screen);
        }
    }

    #[test]
    fn sign_in_busy_back_calls_real_cancel_auth_and_ignores_late_channel() {
        let (mut app, ctx) = make_app(Screen::SignIn);
        app.busy = true;
        app.auth_generation = 10;
        let cancel = tokio_util::sync::CancellationToken::new();
        app.auth_cancel = Some(cancel.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        app.result = Some(rx);
        let generation_before = app.auth_generation;

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::CancelLogin));
        assert!(!app.busy && !app.restoring, "cancel_auth cleared busy");
        assert!(app.result.is_none(), "result receiver dropped");
        assert!(app.auth_cancel.is_none(), "auth cancel handle taken");
        assert!(cancel.is_cancelled(), "cancellation token really cancelled");
        assert_eq!(app.auth_generation, generation_before.wrapping_add(1));
        assert_eq!(app.screen, Screen::SignIn);
        assert_eq!(app.token, "root-token-keep");
        drop(tx);
        app.poll();
        assert_eq!(app.screen, Screen::SignIn, "no late jump to Devices");

        // Restoring busy also maps to CancelLogin on SignIn.
        let (mut restore_app, rctx) = make_app(Screen::SignIn);
        restore_app.restoring = true;
        press_back(&mut restore_app, &rctx);
        assert_eq!(restore_app.last_back_action, Some(BackAction::CancelLogin));
        assert!(!restore_app.restoring);

        // back_override also maps to CancelLogin (W-04 compatible hook).
        let (mut override_app, octx) = make_app(Screen::Devices);
        override_app.busy = true;
        override_app.back_override = Some(BackAction::CancelLogin);
        press_back(&mut override_app, &octx);
        assert_eq!(override_app.last_back_action, Some(BackAction::CancelLogin));
        assert!(!override_app.busy && override_app.back_override.is_none());
    }

    #[test]
    fn a1_auth_modal_priority_chain_preserved_through_real_back() {
        let (mut app, ctx) = make_app(Screen::SignIn);
        app.confirm_reset_identity = true;
        app.cert_dialog_open = true;
        app.busy = true;
        app.auth_cancel = Some(tokio_util::sync::CancellationToken::new());

        press_back(&mut app, &ctx);
        assert_eq!(
            app.last_back_action,
            Some(BackAction::CloseResetIdentityConfirm)
        );
        assert!(!app.confirm_reset_identity && app.cert_dialog_open && app.busy);

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::CloseCertDialog));
        assert!(!app.cert_dialog_open && app.busy);

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::CancelLogin));
        assert!(!app.busy);

        press_back(&mut app, &ctx);
        assert_eq!(app.last_back_action, Some(BackAction::MoveTaskToBack));
        assert_eq!(app.screen, Screen::SignIn);

        let (mut dev_app, dctx) = make_app(Screen::Devices);
        dev_app.confirm_sign_out = true;
        press_back(&mut dev_app, &dctx);
        assert!(!dev_app.confirm_sign_out && dev_app.screen == Screen::Devices);
        assert_eq!(dev_app.token, "root-token-keep");

        dev_app.cert_dialog_open = true;
        press_back(&mut dev_app, &dctx);
        assert!(!dev_app.cert_dialog_open && dev_app.screen == Screen::Devices);

        dev_app.confirm_reset_identity = true;
        press_back(&mut dev_app, &dctx);
        assert!(!dev_app.confirm_reset_identity && dev_app.screen == Screen::Devices);
    }

    #[test]
    fn predictive_back_preview_never_mutates_navigation_and_invoke_counts_once() {
        let (mut app, ctx) = make_app(Screen::Viewer);
        attach_live_video(&mut app, &ctx);
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(411.0, 891.0));
        app.viewer
            .viewport
            .set_zoom(2.0, area.center(), area, app.video_size);
        app.latched.toggle(crate::ui::keys::usage::ALT_LEFT);
        app.chrome.show();
        let zoom_before = app.viewer.viewport.zoom;
        let gen_before = app.session_generation;

        // Simulate bridge batch arrival + handle_back, then draw real preview path.
        let feed_and_frame = |app: &mut ControllerApp, raw: &str| {
            let signals = parse_back_batch(raw);
            let n = reduce_back_signals(&mut app.back_preview, &signals);
            app.pending_back_invokes = app.pending_back_invokes.saturating_add(n);
            app.last_back_action = None;
            run_frame(app, &ctx, 411.0, vec![], |app, ui| {
                app.handle_back(ui.ctx());
                app.draw_pages_with_preview(ui);
            })
        };

        // Start -> Progress: preview active, real shifted frame + scrim drawn, zero Back.
        let _ = feed_and_frame(&mut app, "s:0\np:350:0\n");
        assert!(app.back_preview.active && (app.back_preview.progress - 0.35).abs() < 1e-4);
        assert_eq!(app.last_back_action, None, "preview never executes Back");
        assert_eq!(app.screen, Screen::Viewer);
        assert!(app.video.is_some() && app.video_texture.is_some());
        assert_eq!(app.viewer.viewport.zoom, zoom_before);
        assert!(app.chrome.visible());
        assert!(
            app.latched
                .usages()
                .contains(&crate::ui::keys::usage::ALT_LEFT)
        );
        assert_eq!(app.session_generation, gen_before);

        // Cancel: preview resets to default, still zero Back and state untouched.
        let _ = feed_and_frame(&mut app, "c");
        assert_eq!(app.back_preview, BackPreview::default());
        assert_eq!(app.last_back_action, None);
        assert_eq!(app.screen, Screen::Viewer);
        assert_eq!(app.viewer.viewport.zoom, zoom_before);
        assert!(
            app.latched
                .usages()
                .contains(&crate::ui::keys::usage::ALT_LEFT)
        );

        // Invoke after progress commits exactly one Back (ClearLatched) and resets preview.
        let _ = feed_and_frame(&mut app, "s:1\np:600:1\ni");
        assert_eq!(app.back_preview, BackPreview::default());
        assert_eq!(app.last_back_action, Some(BackAction::ClearLatched));
        assert!(app.latched.usages().is_empty());
        assert_eq!(app.screen, Screen::Viewer);
        assert!(
            app.video.is_some(),
            "committed Back from invoke still uses matrix"
        );

        // Bare API 33 "i" executes one Back.
        let _ = feed_and_frame(&mut app, "i");
        assert_eq!(app.last_back_action, Some(BackAction::ResetZoom));
        assert!(!app.viewer.viewport.is_zoomed());

        // Two queued invokes execute at most once per frame without dropping the second.
        app.chrome.show();
        app.last_back_action = None;
        let n = reduce_back_signals(&mut app.back_preview, &parse_back_batch("i\ni"));
        assert_eq!(n, 2);
        app.pending_back_invokes += n;
        let _ = run_frame(&mut app, &ctx, 411.0, vec![], |app, ui| {
            app.handle_back(ui.ctx())
        });
        assert_eq!(app.last_back_action, Some(BackAction::HideHud));
        assert!(!app.chrome.visible());
        assert_eq!(
            app.pending_back_invokes, 1,
            "second invoke deferred to next frame"
        );
        app.last_back_action = None;
        let _ = run_frame(&mut app, &ctx, 411.0, vec![], |app, ui| {
            app.handle_back(ui.ctx())
        });
        assert_eq!(app.last_back_action, Some(BackAction::ShowHud));
        assert!(app.chrome.visible());
        assert_eq!(app.pending_back_invokes, 0);
        assert_eq!(app.session_generation, gen_before);
        assert!(app.video.is_some() && app.video_texture.is_some());

        // MoveTaskToBack is never reached inside Viewer via Back; explicit leave works.
        app.request_leave_session(LeaveTarget::Device, &ctx);
        assert_eq!(app.screen, Screen::Device);
    }
}

#[cfg(test)]
mod w10_deeplink_back_tests {
    use super::*;

    #[test]
    fn deep_link_confirm_back_closes_modal_layer_first() {
        let s = BackState {
            screen: Screen::Viewer,
            deep_link_confirm_open: true,
            leave_confirm_open: true,
            viewer_sheet_open: true,
            clipboard_overlay: true,
            zoomed: true,
            connecting: true,
            ..Default::default()
        };
        assert_eq!(compute_back(&s), BackAction::CloseDeepLinkConfirm);

        let only_sheet = BackState {
            deep_link_confirm_open: false,
            ..s
        };
        assert_ne!(compute_back(&only_sheet), BackAction::CloseDeepLinkConfirm);
        assert_eq!(compute_back(&only_sheet), BackAction::CloseLeaveConfirm);

        let none_open = BackState {
            deep_link_confirm_open: false,
            leave_confirm_open: false,
            viewer_sheet_open: false,
            clipboard_overlay: false,
            zoomed: false,
            connecting: false,
            screen: Screen::Viewer,
            ..Default::default()
        };
        assert_ne!(compute_back(&none_open), BackAction::CloseDeepLinkConfirm);
        assert_eq!(compute_back(&none_open), BackAction::HideHud);

        let device_screen = BackState {
            screen: Screen::Device,
            deep_link_confirm_open: true,
            ..Default::default()
        };
        assert_eq!(
            compute_back(&device_screen),
            BackAction::CloseDeepLinkConfirm
        );
    }
}
