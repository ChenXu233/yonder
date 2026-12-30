#![allow(dead_code)]
//! Root-only bridge between pure egui form state and native Android `FieldOverlay` / `InsetsBridge`.
//! All pure state machines, URL/credential prechecks, Autofill generation gating and repaint
//! interval math run on the host; JNI is strictly isolated behind `#[cfg(target_os = "android")]`
//! and loads classes from the embedded `OUT_DIR/classes.dex` via one shared
//! `InMemoryDexClassLoader` (cargo-apk NativeActivity APKs ship no root `classes.dex`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use egui::{Rect, pos2, vec2};
#[cfg(test)]
use farwing_client_core::account::login::Credentials;
use farwing_client_core::account::server::ServerConfig;

use crate::field_overlay::{AutofillCoordinator, FieldOverlayRects, OverlayEvent, RectPx};
use crate::files_page::FilesPageState;
use crate::insets::{EdgeInsets, InsetsSnapshot, SNAPSHOT_LEN};
use crate::intent::Native;
use crate::native_fields::{
    self, FieldTextSync, KEY_FILES_NEW_FOLDER, KEY_FILES_RENAME, KEY_LOGIN_PASSWORD,
    KEY_LOGIN_SERVER, KEY_LOGIN_USERNAME, NativeFieldSpec,
};
use crate::ui::login::{CHANGED_PASSWORD, CHANGED_SERVER, CHANGED_USERNAME, LoginForm};

/// IME visibility for Back/HUD decisions from `InsetsBridge` snapshot.
pub fn keyboard_visible_from_snapshot(snap: &InsetsSnapshot) -> bool {
    snap.ime_visible || (snap.ime_animating && snap.ime.bottom > 1.0)
}

/// Safe content rectangle in egui points for a page inside `area` (already points-scaled).
pub fn local_page_safe_rect(insets_pt: &InsetsSnapshot, area: Rect, avoid_ime: bool) -> Rect {
    let r = insets_pt.content_safe_rect(area.width(), area.height(), avoid_ime);
    Rect::from_min_size(
        pos2(area.left() + r.left, area.top() + r.top),
        vec2(r.width(), r.height()),
    )
}

/// True only when a native field rect overlaps the visible (IME-safe) region by a real area.
pub fn rect_visible_for_touch(field_rect_pt: Rect, safe_rect_pt: Rect) -> bool {
    let overlap = field_rect_pt.intersect(safe_rect_pt);
    overlap.width() > 1.0 && overlap.height() > 1.0
}

/// Viewer input routing gate: remote keyboard open NEVER blocks canvas input;
/// only real overlay/sheet layers block pointer delivery to the remote host.
/// Returns `(window_active, input_blocked)`.
pub fn viewer_route_gate(
    screen_is_viewer: bool,
    window_focused: bool,
    _remote_bar_open: bool,
    overlay_blocked: bool,
    sheet_open: bool,
) -> (bool, bool) {
    let active = screen_is_viewer && window_focused;
    (active, active && (overlay_blocked || sheet_open))
}

/// Physical-px touch point `(px, py)` hit test against egui-point rectangles `rects_pt`.
pub fn point_hits_rects_px(rects_pt: &[Rect], px: f32, py: f32, ppp: f32) -> bool {
    let scale = if ppp.is_finite() && ppp > 0.0 {
        ppp
    } else {
        1.0
    };
    let p = pos2(px / scale, py / scale);
    rects_pt.iter().any(|r| r.contains(p))
}

/// Repaint deadline for active text-input states. Pure idle input returns `None`
/// (never a fixed 25ms loop); Java `nativeWake` callbacks wake Rust on new events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepaintNeeds {
    pub queue_delay: Option<Duration>,
    pub coalesce_delay: Option<Duration>,
    pub transition_active: bool,
}

pub fn input_repaint_delay(needs: &RepaintNeeds) -> Option<Duration> {
    let mut next = needs.queue_delay;
    if let Some(c) = needs.coalesce_delay {
        next = Some(next.map_or(c, |n| n.min(c)));
    }
    if let Some(d) = next {
        return Some(d.max(Duration::from_millis(1)));
    }
    if needs.transition_active {
        return Some(Duration::from_millis(16));
    }
    None
}

// ------------------------------------------------------------------ URL & credential prechecks

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerUrlPrecheck {
    pub origin: Option<String>,
    pub must_https: bool,
    pub drops_subpath: bool,
    pub invalid: bool,
}

/// Detects non-root path, non-empty query or non-empty fragment after authority
/// (parts that `ServerConfig::new` strips via `set_path("")`/`set_query(None)`/`set_fragment(None)`).
pub fn has_ignored_subparts(input: &str) -> bool {
    let t = input.trim();
    let rest = match t.find("://") {
        Some(p) => &t[p + 3..],
        None => t,
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if auth_end >= rest.len() {
        return false;
    }
    let tail = &rest[auth_end..];
    // Strip fragment part first for query detection, but track fragment separately.
    let (before_frag, frag) = match tail.find('#') {
        Some(p) => (&tail[..p], &tail[p + 1..]),
        None => (tail, ""),
    };
    let query_nonempty = match before_frag.find('?') {
        Some(q) => q + 1 < before_frag.len(),
        None => false,
    };
    let path_part = before_frag.split('?').next().unwrap_or("");
    let path_dropped = if path_part.starts_with('/') {
        path_part != "/" && !path_part.is_empty()
    } else {
        false
    };
    path_dropped || query_nonempty || !frag.is_empty()
}

pub fn precheck_server_url(input: &str) -> ServerUrlPrecheck {
    let t = input.trim();
    let lower = t.to_ascii_lowercase();
    let must_https = lower.starts_with("http://");
    let drops_subpath = has_ignored_subparts(t);
    match ServerConfig::new(t, None, None) {
        Ok(cfg) => ServerUrlPrecheck {
            origin: Some(cfg.origin().to_owned()),
            must_https: false,
            drops_subpath,
            invalid: false,
        },
        Err(_) => ServerUrlPrecheck {
            origin: None,
            must_https,
            drops_subpath,
            invalid: true,
        },
    }
}

impl ServerUrlPrecheck {
    pub fn supporting_text(&self, lang_en: bool, _fallback: &str) -> String {
        if self.must_https {
            return if lang_en {
                "Must use https:// (plain http:// is not supported)".to_owned()
            } else {
                "必须使用 https:// 地址（不支持明文 http://）".to_owned()
            };
        }
        match &self.origin {
            Some(origin) => {
                if self.drops_subpath {
                    if lang_en {
                        format!("{origin} · origin only; subpath/query/fragment will be ignored")
                    } else {
                        format!("{origin} · 仅保留规范化源，子路径/查询参数/锚点将被忽略")
                    }
                } else {
                    origin.clone()
                }
            }
            None => {
                if lang_en {
                    "Invalid server address; use https:// host or host:port".to_owned()
                } else {
                    "服务器地址无效，请填写 https:// 主机或 主机:端口".to_owned()
                }
            }
        }
    }
}

/// Username rule matching `farwing_client_core::account::login::Credentials` (trim, no control, <=128 UTF-8 bytes).
pub fn valid_username_field(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && !t.chars().any(char::is_control) && t.len() <= 128
}

/// Password rule matching `Credentials` (non-empty, <=1024 UTF-8 bytes) plus explicit newline rejection.
pub fn valid_password_field(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.contains('\r') && !s.contains('\n')
}

pub fn password_newline_error_text(lang_en: bool) -> String {
    if lang_en {
        "Password must not contain line breaks (\\n or \\r); fix it before signing in".to_owned()
    } else {
        "密码不能包含换行（\\n 或 \\r），请修正后再登录".to_owned()
    }
}

pub fn server_https_error_text(lang_en: bool) -> String {
    if lang_en {
        "Server address must use https://".to_owned()
    } else {
        "服务器地址必须使用 https://（不支持 http://）".to_owned()
    }
}

pub fn newline_field_error_text(lang_en: bool, field_name: &str) -> String {
    if lang_en {
        format!("{field_name} cannot contain line breaks")
    } else {
        format!("{field_name}不能包含换行，请修正后再继续")
    }
}

// ------------------------------------------------------------------ Bridge pure state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeOp {
    RequestFocusKeyboard,
    HideKeyboard,
    CommitAutofill,
    CancelAutofill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayUserAction {
    Next(String),
    SubmitLogin,
    CommitNumeric(String),
    ConfirmFile(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteBarKeyRoute {
    NativeHardware,
    JavaImeDelegate,
    Neither,
}

/// Single-route decision mirrored by Java `RemoteEditor`: hardware keys (`device_id != -1`)
/// belong exclusively to native `android_input`; Java `pkey` only handles IME explicit
/// `InputConnection.sendKeyEvent` delegates from the virtual keyboard (`device_id == -1`).
pub fn remote_bar_key_route(device_id: i32, from_input_connection: bool) -> RemoteBarKeyRoute {
    if device_id != crate::input_router::VIRTUAL_KEYBOARD_DEVICE_ID {
        RemoteBarKeyRoute::NativeHardware
    } else if from_input_connection {
        RemoteBarKeyRoute::JavaImeDelegate
    } else {
        RemoteBarKeyRoute::Neither
    }
}

pub struct OverlayBridge {
    /// Raw physical-px insets snapshot (`insets_raw` parsed from it).
    pub insets_px: [f32; 24],
    pub insets_raw: InsetsSnapshot,
    /// Points-scaled snapshot for the current frame's `pixels_per_point`.
    pub insets: InsetsSnapshot,
    pub field_rects_px: FieldOverlayRects,
    pub touch_block_rects_pt: Vec<Rect>,
    pub focused_key: Option<String>,
    pub focused_keys: BTreeSet<String>,
    pub ime_visible_from_insets: bool,
    pub ime_back_consumed: bool,
    pub autofill: AutofillCoordinator,
    pub actions: Vec<OverlayUserAction>,
    pub ops: Vec<(BridgeOp, Option<String>)>,
    ime_edge_frames: u8,
    last_form_seen: [String; 3],
    mirrors: BTreeMap<String, FieldTextSync>,
    field_egui_ids: BTreeMap<String, egui::Id>,
    prev_focus_scroll: Option<String>,
    prev_ime_visible_scroll: bool,
    close_remote_editor: bool,
    was_suppressed: bool,
    #[cfg(target_os = "android")]
    android: Option<AndroidOverlay>,
    #[cfg(target_os = "android")]
    android_activity_ptr: *mut std::ffi::c_void,
}

impl Default for OverlayBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayBridge {
    pub fn new() -> Self {
        let mut raw = [0f32; SNAPSHOT_LEN];
        raw[20] = 1.0;
        raw[21] = 1.0;
        let snap = InsetsSnapshot::from_slice(&raw).unwrap_or(InsetsSnapshot {
            ime: EdgeInsets::default(),
            system_bars: EdgeInsets::default(),
            cutout: EdgeInsets::default(),
            system_gestures: EdgeInsets::default(),
            mandatory_system_gestures: EdgeInsets::default(),
            density: 1.0,
            font_scale: 1.0,
            ime_visible: false,
            ime_animating: false,
        });
        Self {
            insets_px: raw,
            insets_raw: snap,
            insets: snap,
            field_rects_px: FieldOverlayRects::new(),
            touch_block_rects_pt: Vec::new(),
            focused_key: None,
            focused_keys: BTreeSet::new(),
            ime_visible_from_insets: false,
            ime_back_consumed: false,
            autofill: AutofillCoordinator::new(),
            actions: Vec::new(),
            ops: Vec::new(),
            ime_edge_frames: 0,
            last_form_seen: [String::new(), String::new(), String::new()],
            mirrors: BTreeMap::new(),
            field_egui_ids: BTreeMap::new(),
            prev_focus_scroll: None,
            prev_ime_visible_scroll: false,
            close_remote_editor: false,
            was_suppressed: false,
            #[cfg(target_os = "android")]
            android: None,
            #[cfg(target_os = "android")]
            android_activity_ptr: std::ptr::null_mut(),
        }
    }

    pub fn update_insets_px(&mut self, raw: [f32; 24], ppp: f32) {
        let was_visible = self.ime_visible_from_insets;
        self.insets_px = raw;
        if let Some(snap) = InsetsSnapshot::from_slice(&raw) {
            self.insets_raw = snap;
        }
        self.ime_visible_from_insets = keyboard_visible_from_snapshot(&self.insets_raw);
        if self.ime_visible_from_insets != was_visible {
            self.ime_edge_frames = 6;
        }
        let scale = if ppp.is_finite() && ppp > 0.0 {
            ppp
        } else {
            1.0
        };
        self.insets = self.insets_raw.scaled_to_points(scale);
    }

    pub fn ime_visible_for_back(&self) -> bool {
        self.ime_visible_from_insets || self.focused_key.is_some()
    }

    pub fn is_local_ime_active(&self) -> bool {
        self.ime_visible_for_back()
    }

    pub fn ime_transition_active(&self) -> bool {
        self.insets_raw.ime_animating || self.ime_edge_frames > 0
    }

    pub fn should_close_remote_for_local_focus(&self, remote_editor_open: bool) -> bool {
        remote_editor_open && self.focused_key.is_some()
    }

    pub fn take_close_remote_editor(&mut self) -> bool {
        std::mem::take(&mut self.close_remote_editor)
    }

    pub fn take_actions(&mut self) -> Vec<OverlayUserAction> {
        std::mem::take(&mut self.actions)
    }

    pub fn take_ops(&mut self) -> Vec<(BridgeOp, Option<String>)> {
        std::mem::take(&mut self.ops)
    }

    fn mirror_mut(&mut self, key: &str, initial: &str) -> &mut FieldTextSync {
        self.mirrors
            .entry(key.to_owned())
            .or_insert_with(|| FieldTextSync::new(initial))
    }

    pub fn mirror_text_and_token(&self, key: &str) -> Option<(String, u64)> {
        self.mirrors.get(key).map(|m| (m.text.clone(), m.token))
    }

    fn push_op(&mut self, op: BridgeOp, arg: Option<String>) {
        if self.ops.len() < 512 {
            self.ops.push((op, arg));
        }
    }

    // ------------------------------------------------------ Autofill generation gate

    pub fn autofill_on_login_started(&mut self, generation: u64) {
        if self.autofill.on_login_started(generation) {
            self.push_op(BridgeOp::CancelAutofill, None);
        }
    }

    pub fn autofill_on_login_succeeded(&mut self, generation: u64) {
        if self.autofill.on_login_succeeded(generation) {
            self.push_op(BridgeOp::CommitAutofill, None);
        }
    }

    pub fn autofill_on_login_failed(&mut self, generation: u64) {
        if self.autofill.on_login_failed_or_cancelled(generation) {
            self.push_op(BridgeOp::CancelAutofill, None);
        }
    }

    pub fn autofill_on_cancel_current(&mut self) {
        if let Some(generation) = self.autofill.pending_login_gen {
            self.autofill_on_login_failed(generation);
        }
    }

    pub fn autofill_reset(&mut self) {
        self.autofill.reset();
        self.push_op(BridgeOp::CancelAutofill, None);
    }

    // ------------------------------------------------------ Focus & IME control

    pub fn request_focus_and_keyboard(&mut self, key: &str) {
        self.focused_key = Some(key.to_owned());
        self.focused_keys = BTreeSet::from([key.to_owned()]);
        self.push_op(BridgeOp::RequestFocusKeyboard, Some(key.to_owned()));
    }

    pub fn request_focus_only(&mut self, key: &str) {
        self.focused_key = Some(key.to_owned());
        self.focused_keys = BTreeSet::from([key.to_owned()]);
    }

    pub fn clear_focus_state_only(&mut self) {
        self.focused_key = None;
        self.focused_keys.clear();
    }

    pub fn queue_hide_keyboard(&mut self) {
        self.push_op(BridgeOp::HideKeyboard, None);
    }

    pub fn hide_local_keyboard(&mut self, ctx: &egui::Context) {
        self.focused_key = None;
        self.focused_keys.clear();
        self.ime_visible_from_insets = false;
        self.ime_edge_frames = 0;
        self.push_op(BridgeOp::HideKeyboard, None);
        let ids: Vec<egui::Id> = self.field_egui_ids.values().copied().collect();
        ctx.memory_mut(|m| {
            for id in ids {
                m.surrender_focus(id);
            }
        });
        native_fields::set_native_focused_keys(ctx, &self.focused_keys);
    }

    // ------------------------------------------------------ Pure event application

    pub fn apply_event_pure(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
        ev: OverlayEvent,
        native_text: Option<String>,
    ) {
        match ev {
            OverlayEvent::Change(key) => {
                if let Some(text) = native_text {
                    self.mirror_mut(&key, &text).on_native(&text);
                    match key.as_str() {
                        KEY_LOGIN_SERVER => {
                            form.server = text;
                            form.server_error.clear();
                            form.changed_mask |= CHANGED_SERVER;
                            let pre = precheck_server_url(&form.server);
                            form.server_origin_hint = if form.server.trim().is_empty() {
                                String::new()
                            } else {
                                pre.supporting_text(form.language_en, "")
                            };
                        }
                        KEY_LOGIN_USERNAME => {
                            form.username = text;
                            form.username_error.clear();
                            form.changed_mask |= CHANGED_USERNAME;
                        }
                        KEY_LOGIN_PASSWORD => {
                            form.password = text;
                            form.password_error.clear();
                            form.changed_mask |= CHANGED_PASSWORD;
                        }
                        k if k == KEY_FILES_NEW_FOLDER => files.new_folder_name = text,
                        k if k == KEY_FILES_RENAME => files.rename_name = text,
                        _ => {
                            if let Some(egui_id) = self.field_egui_ids.get(&key).copied() {
                                ctx.data_mut(|d| d.insert_temp(egui_id, text));
                            }
                            native_fields::set_native_draft_open(ctx, &key, true);
                            native_fields::clear_field_error(ctx, &key);
                        }
                    }
                }
            }
            OverlayEvent::Focus(key) => {
                self.focused_key = Some(key.clone());
                self.focused_keys = BTreeSet::from([key]);
                self.close_remote_editor = true;
            }
            OverlayEvent::Blur(key) => {
                self.focused_keys.remove(&key);
                if self.focused_key.as_deref() == Some(key.as_str()) {
                    self.focused_key = None;
                }
            }
            OverlayEvent::Next(key) => {
                self.actions.push(OverlayUserAction::Next(key));
            }
            OverlayEvent::Submit(key) => match key.as_str() {
                KEY_LOGIN_PASSWORD => self.actions.push(OverlayUserAction::SubmitLogin),
                KEY_LOGIN_SERVER | KEY_LOGIN_USERNAME => {
                    self.actions.push(OverlayUserAction::Next(key));
                }
                k if k == KEY_FILES_NEW_FOLDER || k == KEY_FILES_RENAME => {
                    self.actions
                        .push(OverlayUserAction::ConfirmFile(key.to_owned()));
                }
                _ => self.actions.push(OverlayUserAction::CommitNumeric(key)),
            },
            OverlayEvent::NewlinePaste(key) => {
                let lang_en = form.language_en;
                match key.as_str() {
                    KEY_LOGIN_PASSWORD => {
                        form.password_error = password_newline_error_text(lang_en);
                    }
                    KEY_LOGIN_SERVER => {
                        form.server_error = newline_field_error_text(
                            lang_en,
                            if lang_en {
                                "Server address"
                            } else {
                                "服务器地址"
                            },
                        );
                    }
                    KEY_LOGIN_USERNAME => {
                        form.username_error = newline_field_error_text(
                            lang_en,
                            if lang_en { "Username" } else { "用户名" },
                        );
                    }
                    _ => {
                        native_fields::set_field_error(
                            ctx,
                            &key,
                            &newline_field_error_text(
                                lang_en,
                                if lang_en { "Input" } else { "输入内容" },
                            ),
                        );
                    }
                }
            }
        }
    }

    fn write_text_into_state(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
        key: &str,
        text: &str,
    ) {
        self.mirror_mut(key, text).on_native(text);
        match key {
            KEY_LOGIN_SERVER => form.server = text.to_owned(),
            KEY_LOGIN_USERNAME => form.username = text.to_owned(),
            KEY_LOGIN_PASSWORD => form.password = text.to_owned(),
            KEY_FILES_NEW_FOLDER => files.new_folder_name = text.to_owned(),
            KEY_FILES_RENAME => files.rename_name = text.to_owned(),
            _ => {
                if let Some(egui_id) = self.field_egui_ids.get(key).copied() {
                    ctx.data_mut(|d| d.insert_temp(egui_id, text.to_owned()));
                }
            }
        }
    }

    fn begin_frame_state(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
    ) {
        self.ime_back_consumed = false;
        if self.ime_edge_frames > 0 {
            self.ime_edge_frames -= 1;
        }
        // Detect external Rust mutations before applying native events.
        if form.server != self.last_form_seen[0] {
            let t = form.server.clone();
            self.mirror_mut(KEY_LOGIN_SERVER, &t).on_external(&t);
            self.last_form_seen[0] = form.server.clone();
        }
        if form.username != self.last_form_seen[1] {
            let t = form.username.clone();
            self.mirror_mut(KEY_LOGIN_USERNAME, &t).on_external(&t);
            self.last_form_seen[1] = form.username.clone();
        }
        if form.password != self.last_form_seen[2] {
            let t = form.password.clone();
            self.mirror_mut(KEY_LOGIN_PASSWORD, &t).on_external(&t);
            self.last_form_seen[2] = form.password.clone();
        }
        // Numeric drafts stored in ctx.data under their egui draft id:
        let tracked_numeric: Vec<(String, egui::Id)> = self
            .mirrors
            .keys()
            .filter_map(|k| {
                if k.starts_with("settings.rate.") {
                    self.field_egui_ids
                        .get(k)
                        .copied()
                        .map(|id| (k.clone(), id))
                } else {
                    None
                }
            })
            .collect();
        for (key, egui_id) in tracked_numeric {
            if let Some(draft) = ctx.data(|d| d.get_temp::<String>(egui_id)) {
                if self.mirrors.get(&key).is_some_and(|m| m.text != draft) {
                    self.mirror_mut(&key, &draft).on_external(&draft);
                }
            }
        }
        if let Some(m) = self.mirrors.get(KEY_FILES_NEW_FOLDER) {
            if m.text != files.new_folder_name {
                let t = files.new_folder_name.clone();
                self.mirror_mut(KEY_FILES_NEW_FOLDER, &t).on_external(&t);
            }
        }
        if let Some(m) = self.mirrors.get(KEY_FILES_RENAME) {
            if m.text != files.rename_name {
                let t = files.rename_name.clone();
                self.mirror_mut(KEY_FILES_RENAME, &t).on_external(&t);
            }
        }
    }

    fn sync_context_flags(&mut self, ctx: &egui::Context) {
        let mut targets = BTreeSet::new();
        let focus_edge = self.focused_key != self.prev_focus_scroll;
        let ime_edge = self.ime_visible_from_insets && !self.prev_ime_visible_scroll;
        if (focus_edge || ime_edge)
            && let Some(key) = self.focused_key.as_ref()
        {
            targets.insert(key.clone());
        }
        self.prev_focus_scroll = self.focused_key.clone();
        self.prev_ime_visible_scroll = self.ime_visible_from_insets;
        native_fields::set_scroll_targets(ctx, &targets);
        native_fields::set_native_focused_keys(ctx, &self.focused_keys);
    }

    pub fn poll_before_ui(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
        _remote_editor_open: bool,
    ) {
        self.begin_frame_state(ctx, form, files);
        self.refresh_insets_from_java(ctx.pixels_per_point());

        #[cfg(target_os = "android")]
        {
            let events = self.java_poll_event_lines();
            for line in events {
                if let Some(ev) = crate::field_overlay::parse_overlay_event(&line) {
                    self.apply_android_event(ctx, form, files, ev);
                }
            }
        }

        self.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];
        self.sync_context_flags(ctx);
    }

    /// Reads latest native text synchronously (Java `getText`) before Back commits a draft,
    /// or before login submission. Also consumes simulated texts on host tests.
    pub fn pull_java_texts_now(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
    ) {
        let keys: Vec<String> = self.field_egui_ids.keys().cloned().collect();
        for key in keys {
            if let Some(text) = self.java_get_text(&key) {
                self.write_text_into_state(ctx, form, files, &key, &text);
            } else if let Some(text) = native_fields::take_simulated_text(ctx, &key) {
                self.write_text_into_state(ctx, form, files, &key, &text);
            }
        }
        self.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];
    }

    /// Pulls only non-login native drafts (numeric settings drafts) into their
    /// `ctx.data` draft slots without touching `LoginForm` / `FilesPageState`
    /// (used by link copy pre-commit). Consumes simulated texts on host.
    pub fn pull_drafts_only(&mut self, ctx: &egui::Context) {
        let pairs: Vec<(String, egui::Id)> = self
            .field_egui_ids
            .iter()
            .filter(|(k, _)| k.starts_with("settings.rate."))
            .map(|(k, id)| (k.clone(), *id))
            .collect();
        for (key, egui_id) in pairs {
            let text = self
                .java_get_text(&key)
                .or_else(|| native_fields::take_simulated_text(ctx, &key));
            if let Some(text) = text {
                self.mirror_mut(&key, &text).on_native(&text);
                ctx.data_mut(|d| d.insert_temp(egui_id, text));
            }
        }
    }

    pub fn pull_login_texts_java(&mut self, form: &mut LoginForm) {
        #[cfg(target_os = "android")]
        for (key, slot) in [
            (KEY_LOGIN_SERVER, 0usize),
            (KEY_LOGIN_USERNAME, 1),
            (KEY_LOGIN_PASSWORD, 2),
        ] {
            if let Some(text) = self.java_get_text(key) {
                self.mirror_mut(key, &text).on_native(&text);
                match slot {
                    0 => form.server = text,
                    1 => form.username = text,
                    _ => form.password = text,
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = form;
        self.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_frame(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
        suppressed: bool,
        remote_editor_open: bool,
    ) {
        // Execute focus requests coming from pure egui slots (clicks/tests/use_password).
        for key in native_fields::take_focus_requests(ctx) {
            self.request_focus_and_keyboard(&key);
        }
        if native_fields::take_hide_ime(ctx) {
            self.hide_local_keyboard(ctx);
        }

        let specs = native_fields::frame_specs(ctx);
        let old_field_keys: BTreeSet<String> = self.field_egui_ids.keys().cloned().collect();
        self.field_egui_ids = specs.iter().map(|s| (s.key.clone(), s.egui_id)).collect();

        let active = !suppressed && !remote_editor_open;
        if !active {
            self.clear_focus_state_only();
        } else {
            // Bidirectional egui focus mirror for dummy slots (keeps focus ring and host tests aligned).
            if let Some(fk) = self.focused_key.clone() {
                if let Some(spec) = specs.iter().find(|s| s.key == fk) {
                    let fid = spec.egui_id;
                    if ctx.memory(|m| m.focused()) != Some(fid) {
                        ctx.memory_mut(|m| m.request_focus(fid));
                    }
                }
            } else if let Some(mem_focus) = ctx.memory(|m| m.focused()) {
                if let Some(spec) = specs.iter().find(|s| s.egui_id == mem_focus) {
                    self.focused_key = Some(spec.key.clone());
                    self.focused_keys = BTreeSet::from([spec.key.clone()]);
                }
            }
        }

        // Prune focus only when a previously-registered field left the registry
        // (never on the click frame where draft opens one frame before its slot
        // registers; page switches prune via previous frame's `field_egui_ids`).
        let live_keys: BTreeSet<String> = specs.iter().map(|s| s.key.clone()).collect();
        if self
            .focused_key
            .as_ref()
            .is_some_and(|k| old_field_keys.contains(k) && !live_keys.contains(k))
        {
            self.clear_focus_state_only();
        }

        for spec in &specs {
            let initial = self.initial_text_for(spec, ctx, form, files);
            self.mirror_mut(&spec.key, &initial);
        }
        for spec in &specs {
            let cur_text = self.current_text_for(spec, ctx, form, files);
            if let Some(m) = self.mirrors.get_mut(&spec.key) {
                if m.text != cur_text {
                    m.on_external(&cur_text);
                }
            }
        }
        self.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];

        self.field_rects_px.clear();
        let safe_rect = local_page_safe_rect(&self.insets, ctx.viewport_rect(), true);
        if active {
            for spec in &specs {
                if rect_visible_for_touch(spec.rect_pt, safe_rect) {
                    let ppp = ctx.pixels_per_point().max(0.01);
                    let r = spec.rect_pt;
                    self.field_rects_px.set(
                        spec.key.clone(),
                        RectPx {
                            x: r.left() * ppp,
                            y: r.top() * ppp,
                            w: r.width() * ppp,
                            h: r.height() * ppp,
                        },
                    );
                }
            }
        }
        self.touch_block_rects_pt = if active {
            native_fields::all_touch_block_rects(ctx)
        } else {
            Vec::new()
        };
        self.sync_context_flags(ctx);

        #[cfg(target_os = "android")]
        {
            self.sync_java_overlay(ctx, &specs, form, active);
            self.execute_ops_java();
        }
        #[cfg(not(target_os = "android"))]
        {
            if !active {
                self.push_op(BridgeOp::HideKeyboard, None);
            }
            let _ = files;
        }
    }

    fn initial_text_for(
        &self,
        spec: &NativeFieldSpec,
        ctx: &egui::Context,
        form: &LoginForm,
        files: &FilesPageState,
    ) -> String {
        match spec.key.as_str() {
            KEY_LOGIN_SERVER => form.server.clone(),
            KEY_LOGIN_USERNAME => form.username.clone(),
            KEY_LOGIN_PASSWORD => form.password.clone(),
            KEY_FILES_NEW_FOLDER => files.new_folder_name.clone(),
            KEY_FILES_RENAME => files.rename_name.clone(),
            _ => ctx.data(|d| d.get_temp::<String>(spec.egui_id).unwrap_or_default()),
        }
    }

    fn current_text_for(
        &self,
        spec: &NativeFieldSpec,
        ctx: &egui::Context,
        form: &LoginForm,
        files: &FilesPageState,
    ) -> String {
        self.initial_text_for(spec, ctx, form, files)
    }

    // ------------------------------------------------------ Android JNI implementation

    #[cfg(target_os = "android")]
    pub fn ensure_android(&mut self, native: Native, ctx: &egui::Context) {
        store_wake_ctx(ctx);
        if native.vm.is_null() || native.activity.is_null() {
            native_fields::set_native_active(ctx, false);
            return;
        }
        let need_new = self.android.is_none() || self.android_activity_ptr != native.activity;
        if need_new {
            self.android = None;
            match AndroidOverlay::create(native) {
                Ok(ao) => {
                    self.android = Some(ao);
                    self.android_activity_ptr = native.activity;
                    native_fields::set_native_active(ctx, true);
                }
                Err(e) => {
                    log::warn!("FieldOverlay/InsetsBridge attach failed: {e}");
                    native_fields::set_native_active(ctx, false);
                }
            }
        } else {
            native_fields::set_native_active(ctx, true);
        }
    }

    #[cfg(target_os = "android")]
    fn refresh_insets_from_java(&mut self, ppp: f32) {
        if let Some(arr) = self.android.as_ref().and_then(|a| a.read_insets_snapshot()) {
            self.update_insets_px(arr, ppp);
        } else {
            let raw = self.insets_px;
            self.update_insets_px(raw, ppp);
        }
    }

    #[cfg(not(target_os = "android"))]
    fn refresh_insets_from_java(&mut self, ppp: f32) {
        let raw = self.insets_px;
        self.update_insets_px(raw, ppp);
    }

    #[cfg(target_os = "android")]
    fn java_poll_event_lines(&self) -> Vec<String> {
        self.android
            .as_ref()
            .map(|a| a.poll_events())
            .unwrap_or_default()
    }

    #[cfg(target_os = "android")]
    fn apply_android_event(
        &mut self,
        ctx: &egui::Context,
        form: &mut LoginForm,
        files: &mut FilesPageState,
        ev: OverlayEvent,
    ) {
        match &ev {
            OverlayEvent::Submit(k) if k == KEY_LOGIN_PASSWORD => {
                // Pull all three login fields so login always submits current Java text.
                self.pull_login_texts_java(form);
                let pw = self.java_get_text(KEY_LOGIN_PASSWORD);
                self.apply_event_pure(ctx, form, files, ev, pw);
            }
            OverlayEvent::Change(key) | OverlayEvent::Next(key) | OverlayEvent::Submit(key) => {
                let text = self.java_get_text(key);
                if matches!(ev, OverlayEvent::Next(_) | OverlayEvent::Submit(_)) {
                    if let Some(t) = &text {
                        self.write_text_into_state(ctx, form, files, key, t);
                    }
                }
                self.apply_event_pure(ctx, form, files, ev, text);
            }
            OverlayEvent::NewlinePaste(key) => {
                let text = self.java_get_text(key);
                self.apply_event_pure(ctx, form, files, ev, text);
            }
            OverlayEvent::Focus(_) | OverlayEvent::Blur(_) => {
                self.apply_event_pure(ctx, form, files, ev, None);
            }
        }
        self.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];
    }

    #[cfg(target_os = "android")]
    fn java_get_text(&self, key: &str) -> Option<String> {
        self.android.as_ref()?.get_text(key)
    }

    #[cfg(not(target_os = "android"))]
    fn java_get_text(&self, _key: &str) -> Option<String> {
        None
    }

    #[cfg(target_os = "android")]
    fn execute_ops_java(&mut self) {
        let ops = self.take_ops();
        if let Some(a) = self.android.as_ref() {
            for (op, arg) in ops {
                match op {
                    BridgeOp::RequestFocusKeyboard => {
                        if let Some(key) = arg {
                            a.request_focus_and_keyboard(&key);
                        }
                    }
                    BridgeOp::HideKeyboard => a.hide_keyboard(),
                    BridgeOp::CommitAutofill => a.commit_autofill(),
                    BridgeOp::CancelAutofill => a.cancel_autofill(),
                }
            }
        }
    }

    #[cfg(target_os = "android")]
    fn sync_java_overlay(
        &self,
        ctx: &egui::Context,
        specs: &[NativeFieldSpec],
        form: &LoginForm,
        active: bool,
    ) {
        let Some(a) = self.android.as_ref() else {
            return;
        };
        let _ = form;
        let ppp = ctx.pixels_per_point().max(0.01);
        a.begin_frame();
        if active {
            for spec in specs {
                let text = self
                    .mirrors
                    .get(&spec.key)
                    .map(|m| m.text.clone())
                    .unwrap_or_default();
                let token = self.mirrors.get(&spec.key).map(|m| m.token).unwrap_or(1);
                let mut s = spec.clone();
                s.focused = self.focused_key.as_deref() == Some(spec.key.as_str());
                a.upsert(&s, &text, token, ppp);
            }
        }
        a.end_frame();
    }
}

#[cfg(not(target_os = "android"))]
impl OverlayBridge {
    pub fn ensure_android(&mut self, _native: Native, ctx: &egui::Context) {
        native_fields::set_native_active(ctx, false);
    }
}

impl OverlayBridge {
    /// Idempotent teardown for `ControllerApp::Drop`: drops the native Android
    /// overlay (whose `Drop` calls `FieldOverlay.destroy()` and
    /// `InsetsBridge.detach(Activity)`), clears focus/touch blocks and queues.
    pub fn cleanup(&mut self) {
        self.focused_key = None;
        self.focused_keys.clear();
        self.touch_block_rects_pt.clear();
        self.field_rects_px.clear();
        self.actions.clear();
        self.ops.clear();
        #[cfg(target_os = "android")]
        {
            self.android = None;
            self.android_activity_ptr = std::ptr::null_mut();
        }
    }
}

impl Drop for OverlayBridge {
    fn drop(&mut self) {
        self.cleanup();
    }
}

// ------------------------------------------------------------------ JNI wake & Android class loader bridge

#[cfg(target_os = "android")]
static WAKE_CTX: std::sync::OnceLock<std::sync::Mutex<Option<egui::Context>>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "android")]
fn store_wake_ctx(ctx: &egui::Context) {
    if let Ok(mut guard) = WAKE_CTX.get_or_init(|| std::sync::Mutex::new(None)).lock() {
        *guard = Some(ctx.clone());
    }
}

#[cfg(target_os = "android")]
pub fn wake_from_java() {
    let ctx = WAKE_CTX
        .get()
        .and_then(|slot| slot.lock().ok())
        .and_then(|guard| guard.as_ref().cloned());
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}

#[cfg(target_os = "android")]
#[jni::jni_mangle("cool.cnb.yonder.FieldOverlay", "nativeWake")]
pub fn field_overlay_native_wake<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: jni::objects::JObject<'local>,
) {
    wake_from_java();
}

static LOCAL_PANEL_WIN_FOCUS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// True while a FieldOverlay child panel window currently holds window focus.
#[allow(dead_code)]
pub fn is_local_panel_window_focused() -> bool {
    LOCAL_PANEL_WIN_FOCUS.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(target_os = "android")]
#[jni::jni_mangle("cool.cnb.yonder.FieldOverlay", "nativePanelWindowFocusChanged")]
pub fn field_overlay_native_panel_window_focus_changed<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: jni::objects::JObject<'local>,
    focused: bool,
) {
    LOCAL_PANEL_WIN_FOCUS.store(focused, std::sync::atomic::Ordering::SeqCst);
    wake_from_java();
}

#[cfg(target_os = "android")]
#[jni::jni_mangle("cool.cnb.yonder.InsetsBridge", "nativeInsetsWake")]
pub fn insets_bridge_native_wake<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: jni::objects::JObject<'local>,
) {
    wake_from_java();
}

#[cfg(target_os = "android")]
#[jni::jni_mangle("cool.cnb.yonder.RemoteEditor", "nativeEditorWake")]
pub fn remote_editor_native_wake<'local>(
    _env: jni::EnvUnowned<'local>,
    _this: jni::objects::JObject<'local>,
) {
    wake_from_java();
}

#[cfg(target_os = "android")]
use jni::{jni_sig, jni_str, objects::JValue};

#[cfg(target_os = "android")]
struct AndroidOverlay {
    vm: jni::JavaVM,
    overlay_obj: jni::objects::Global<jni::objects::JObject<'static>>,
    activity: jni::objects::Global<jni::objects::JObject<'static>>,
    insets_cls: jni::objects::Global<jni::objects::JClass<'static>>,
    _loader: jni::objects::Global<jni::objects::JObject<'static>>,
}

#[cfg(target_os = "android")]
impl AndroidOverlay {
    fn create(native: Native) -> jni::errors::Result<Self> {
        // SAFETY: pointers come from live AndroidApp; attach_current_thread binds env.
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast()) };
        let (overlay_obj, activity, insets_cls, loader_g) =
            vm.attach_current_thread(|env| -> jni::errors::Result<_> {
                let activity =
                    unsafe { jni::objects::JObject::from_raw(env, native.activity.cast()) };
                // Prefer the app PathClassLoader (root classes.dex is packaged into
                // the APK): FieldOverlay.nativeWake / InsetsBridge.nativeInsetsWake
                // must resolve against libfarwing_android.so, which is loaded under
                // this loader. Fall back to ONE shared InMemoryDexClassLoader only
                // for raw cargo-apk builds without root classes.dex.
                let fq_field = concat!(env!("ANDROID_PACKAGE"), ".FieldOverlay");
                let fq_insets = concat!(env!("ANDROID_PACKAGE"), ".InsetsBridge");
                let from_app =
                    crate::intent::load_app_class(env, &activity, fq_field).and_then(|(fc, _)| {
                        crate::intent::load_app_class(env, &activity, fq_insets)
                            .map(|(ic, _)| (fc, ic))
                    });
                let (field_cls, insets_cls_local, loader_g) = if let Some((fc, ic)) = from_app {
                    let parent_loader = env
                        .call_method(
                            &activity,
                            jni_str!("getClassLoader"),
                            jni_sig!("()Ljava/lang/ClassLoader;"),
                            &[],
                        )?
                        .l()?;
                    let lg = env.new_global_ref(&parent_loader)?;
                    (fc, ic, lg)
                } else {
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
                    let field_cls = crate::intent::load_class_via(env, &loader, fq_field)
                        .ok_or(jni::errors::Error::JavaException)?;
                    let insets_cls_local = crate::intent::load_class_via(env, &loader, fq_insets)
                        .ok_or(jni::errors::Error::JavaException)?;
                    let lg = env.new_global_ref(&loader)?;
                    (field_cls, insets_cls_local, lg)
                };

                // libfarwing_android.so is dlopen'd by NativeActivity's native glue
                // (not Java System.loadLibrary), so ART never finds Java_* symbols by
                // name. Bind JNI native methods explicitly via RegisterNatives on
                // the exact JClass objects used by these bridge instances.
                let _ = unsafe {
                    env.register_native_methods(
                        &field_cls,
                        &[
                            jni::NativeMethod::from_raw_parts(
                                jni_str!("nativeWake"),
                                jni_str!("()V"),
                                field_overlay_native_wake as *mut std::ffi::c_void,
                            ),
                            jni::NativeMethod::from_raw_parts(
                                jni_str!("nativePanelWindowFocusChanged"),
                                jni_str!("(Z)V"),
                                field_overlay_native_panel_window_focus_changed
                                    as *mut std::ffi::c_void,
                            ),
                        ],
                    )
                };
                let _ = unsafe {
                    env.register_native_methods(
                        &insets_cls_local,
                        &[jni::NativeMethod::from_raw_parts(
                            jni_str!("nativeInsetsWake"),
                            jni_str!("()V"),
                            insets_bridge_native_wake as *mut std::ffi::c_void,
                        )],
                    )
                };

                let overlay = env.new_object(
                    &field_cls,
                    jni_sig!("(Landroid/app/Activity;)V"),
                    &[JValue::Object(&activity)],
                )?;
                env.call_static_method(
                    &insets_cls_local,
                    jni_str!("attach"),
                    jni_sig!("(Landroid/app/Activity;)V"),
                    &[JValue::Object(&activity)],
                )?;

                let overlay_g = env.new_global_ref(overlay)?;
                let activity_g = env.new_global_ref(&activity)?;
                let insets_cls_g: jni::objects::Global<jni::objects::JClass<'static>> =
                    env.new_global_ref(insets_cls_local)?;
                Ok((overlay_g, activity_g, insets_cls_g, loader_g))
            })?;
        Ok(Self {
            vm,
            overlay_obj,
            activity,
            insets_cls,
            _loader: loader_g,
        })
    }

    fn begin_frame(&self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("beginFrame"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }

    fn end_frame(&self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("endFrame"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }

    fn upsert(&self, spec: &NativeFieldSpec, text: &str, token: u64, ppp: f32) {
        let r = spec.rect_pt;
        let x = r.left() * ppp;
        let y = r.top() * ppp;
        let w = r.width() * ppp;
        let h = r.height() * ppp;
        let input_type = spec.input_type();
        let ime_options = spec.ime_options();
        let autofill = spec.autofill_hint_java();
        let password_mode =
            spec.password_mode || spec.kind == crate::native_fields::NativeFieldKind::Password;
        let show_password = spec.show_password;
        let focused = spec.focused;
        let enabled = spec.enabled;
        let text_size = spec.text_size_sp;
        let tc = color_argb(spec.text_color);
        let hc = color_argb(spec.hint_color);
        let hint = spec.hint.clone();
        let desc = spec.content_desc.clone();

        let _ = self.vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let id_j = env.new_string(&spec.key)?;
            let text_j = env.new_string(text)?;
            let hint_j = env.new_string(&hint)?;
            let desc_j = env.new_string(&desc)?;
            let null_s = jni::objects::JObject::null();
            let autofill_j = env.new_string(&autofill)?;
            let autofill_obj = if autofill.is_empty() { &null_s } else { autofill_j.as_ref() };
            let focused_flag = focused;

            env.call_method(
                self.overlay_obj.as_obj(),
                jni_str!("upsert"),
                jni_sig!(
                    "(Ljava/lang/String;FFFFLjava/lang/String;JLjava/lang/String;Ljava/lang/String;IILjava/lang/String;ZZZZFII)V"
                ),
                &[
                    JValue::Object(&id_j),
                    JValue::Float(x),
                    JValue::Float(y),
                    JValue::Float(w),
                    JValue::Float(h),
                    JValue::Object(&text_j),
                    JValue::Long(token as i64),
                    JValue::Object(&hint_j),
                    JValue::Object(&desc_j),
                    JValue::Int(input_type),
                    JValue::Int(ime_options),
                    JValue::Object(autofill_obj),
                    JValue::Bool(password_mode.into()),
                    JValue::Bool(show_password.into()),
                    JValue::Bool(focused_flag.into()),
                    JValue::Bool(enabled.into()),
                    JValue::Float(text_size),
                    JValue::Int(tc),
                    JValue::Int(hc),
                ],
            )?;
            Ok(())
        });
    }

    fn poll_events(&self) -> Vec<String> {
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<Vec<String>> {
                let obj = env
                    .call_method(
                        self.overlay_obj.as_obj(),
                        jni_str!("pollEvents"),
                        jni_sig!("()[Ljava/lang/String;"),
                        &[],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok(Vec::new());
                }
                let arr = env.cast_local::<jni::objects::JObjectArray>(obj)?;
                let len = arr.len(env)?;
                let mut out = Vec::with_capacity(len.min(512));
                for i in 0..len.min(2048) {
                    let elem = arr.get_element(env, i)?;
                    if elem.is_null() {
                        continue;
                    }
                    let js = env.cast_local::<jni::objects::JString>(elem)?;
                    out.push(js.try_to_string(env)?);
                }
                Ok(out)
            })
            .unwrap_or_default()
    }

    fn get_text(&self, key: &str) -> Option<String> {
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<String> {
                let key_j = env.new_string(key)?;
                let obj = env
                    .call_method(
                        self.overlay_obj.as_obj(),
                        jni_str!("getText"),
                        jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                        &[JValue::Object(&key_j)],
                    )?
                    .l()?;
                if obj.is_null() {
                    return Ok(String::new());
                }
                env.cast_local::<jni::objects::JString>(obj)?
                    .try_to_string(env)
            })
            .ok()
    }

    fn request_focus_and_keyboard(&self, key: &str) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let key_j = env.new_string(key)?;
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("requestFocusAndKeyboard"),
                    jni_sig!("(Ljava/lang/String;)V"),
                    &[JValue::Object(&key_j)],
                )?;
                Ok(())
            });
    }

    fn hide_keyboard(&self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("hideKeyboard"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }

    fn commit_autofill(&self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("commitAutofill"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }

    fn cancel_autofill(&self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("cancelAutofill"),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            });
    }

    fn read_insets_snapshot(&self) -> Option<[f32; SNAPSHOT_LEN]> {
        self.vm
            .attach_current_thread(|env| -> jni::errors::Result<[f32; SNAPSHOT_LEN]> {
                let obj = env
                    .call_static_method(
                        &self.insets_cls,
                        jni_str!("snapshot"),
                        jni_sig!("()[F"),
                        &[],
                    )?
                    .l()?;
                let mut out = [0f32; SNAPSHOT_LEN];
                if !obj.is_null() {
                    let arr = env.cast_local::<jni::objects::JFloatArray>(obj)?;
                    arr.get_region(env, 0, &mut out)?;
                }
                Ok(out)
            })
            .ok()
    }
}

#[cfg(target_os = "android")]
fn color_argb(c: egui::Color32) -> i32 {
    let argb =
        ((c.a() as u32) << 24) | ((c.r() as u32) << 16) | ((c.g() as u32) << 8) | (c.b() as u32);
    argb as i32
}

#[cfg(target_os = "android")]
impl Drop for AndroidOverlay {
    fn drop(&mut self) {
        let _ = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                env.call_method(
                    self.overlay_obj.as_obj(),
                    jni_str!("destroy"),
                    jni_sig!("()V"),
                    &[],
                )?;
                env.call_static_method(
                    &self.insets_cls,
                    jni_str!("detach"),
                    jni_sig!("(Landroid/app/Activity;)V"),
                    &[JValue::Object(self.activity.as_obj())],
                )?;
                Ok(())
            });
    }
}

#[cfg(target_os = "android")]
use jni::refs::Reference as _;

// ------------------------------------------------------------------ Host unit tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field_overlay::OverlayEvent;

    fn ctx() -> egui::Context {
        crate::ui::theme::configure(&egui::Context::default());
        egui::Context::default()
    }

    #[test]
    fn precheck_http_https_origin_and_subpath_hints() {
        let http = precheck_server_url("http://nas.local:8080");
        assert!(http.must_https);
        assert!(http.origin.is_none());
        assert!(http.supporting_text(false, "").contains("https://"));
        assert!(http.supporting_text(true, "").contains("https://"));

        let clean = precheck_server_url("nas.local:8443");
        assert!(!clean.invalid && !clean.must_https && !clean.drops_subpath);
        assert_eq!(clean.origin.as_deref(), Some("https://nas.local:8443"));
        assert_eq!(clean.supporting_text(false, "fb"), "https://nas.local:8443");

        for sub in [
            "https://nas.local:8443/login",
            "https://nas.local:8443?tenant=a",
            "https://nas.local:8443/#frag",
        ] {
            let p = precheck_server_url(sub);
            assert!(p.origin.is_some(), "{sub}");
            assert!(p.drops_subpath, "expected drops_subpath for {sub}");
            let hint = p.supporting_text(false, "");
            assert!(hint.contains("https://nas.local:8443"));
            assert!(hint.contains("忽略"));
        }
        assert!(!precheck_server_url("https://nas.local:8443/").drops_subpath);
        assert!(precheck_server_url("").invalid);
    }

    #[test]
    fn username_password_rules_match_credentials() {
        for name in ["", "   ", "a\nb", "a\0b", &"x".repeat(129)] {
            assert!(!valid_username_field(name));
            assert!(Credentials::new(name, "pw".into()).is_err());
        }
        for name in ["alice", "alice@example.com", &"x".repeat(128)] {
            assert!(valid_username_field(name));
            assert!(Credentials::new(name, "pw".into()).is_ok());
        }
        assert!(valid_password_field("p@ss!"));
        assert!(valid_password_field(&"密".repeat(341))); // 1023 bytes
        assert!(!valid_password_field(&"密".repeat(342))); // 1026 bytes
        assert!(!valid_password_field("pw\ninjected"));
        assert!(!valid_password_field("pw\r\n"));
        assert!(!valid_password_field(""));
        assert!(Credentials::new("u", "密".repeat(341).as_str().to_owned()).is_ok());
    }

    #[test]
    fn token_sync_external_vs_native_on_login_form() {
        let context = ctx();
        let mut b = OverlayBridge::new();
        let mut form = LoginForm::default();
        let mut files = FilesPageState::default();
        b.begin_frame_state(&context, &mut form, &mut files);

        // Simulate Java-native user typing (event arrives).
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Change(KEY_LOGIN_PASSWORD.into()),
            Some("p1".into()),
        );
        let (text1, tok1) = b.mirror_text_and_token(KEY_LOGIN_PASSWORD).unwrap();
        assert_eq!(text1, "p1");
        form.password = text1;
        b.last_form_seen = [
            form.server.clone(),
            form.username.clone(),
            form.password.clone(),
        ];
        b.begin_frame_state(&context, &mut form, &mut files);
        assert_eq!(b.mirror_text_and_token(KEY_LOGIN_PASSWORD).unwrap().1, tok1);

        // External programmatic clear (logout/privacy clear) must bump token.
        form.password.clear();
        b.begin_frame_state(&context, &mut form, &mut files);
        let (text2, tok2) = b.mirror_text_and_token(KEY_LOGIN_PASSWORD).unwrap();
        assert_eq!(text2, "");
        assert!(tok2 > tok1);
    }

    #[test]
    fn newline_paste_error_does_not_inject_newline_into_text() {
        let context = ctx();
        let mut b = OverlayBridge::new();
        let mut form = LoginForm {
            password: "goodpw".into(),
            ..Default::default()
        };
        let mut files = FilesPageState::default();
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::NewlinePaste(KEY_LOGIN_PASSWORD.into()),
            Some("goodpw".into()),
        );
        assert_eq!(form.password, "goodpw");
        assert!(!contains_nl(&form.password));
        assert!(form.password_error.contains("换行"));
    }

    fn contains_nl(s: &str) -> bool {
        s.contains('\n') || s.contains('\r')
    }

    #[test]
    fn next_submit_and_focus_events_drive_actions_and_mutex() {
        let context = ctx();
        let mut b = OverlayBridge::new();
        let mut form = LoginForm::default();
        let mut files = FilesPageState::default();
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Focus(KEY_LOGIN_PASSWORD.into()),
            None,
        );
        assert!(b.should_close_remote_for_local_focus(true));
        assert!(!b.should_close_remote_for_local_focus(false));
        assert_eq!(b.focused_key.as_deref(), Some(KEY_LOGIN_PASSWORD));

        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Next(KEY_LOGIN_SERVER.into()),
            None,
        );
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Submit(KEY_LOGIN_PASSWORD.into()),
            None,
        );
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Submit(KEY_FILES_RENAME.into()),
            None,
        );
        b.apply_event_pure(
            &context,
            &mut form,
            &mut files,
            OverlayEvent::Submit("settings.rate.fps".into()),
            None,
        );
        assert_eq!(
            b.take_actions(),
            vec![
                OverlayUserAction::Next(KEY_LOGIN_SERVER.into()),
                OverlayUserAction::SubmitLogin,
                OverlayUserAction::ConfirmFile(KEY_FILES_RENAME.into()),
                OverlayUserAction::CommitNumeric("settings.rate.fps".into()),
            ]
        );
        assert!(b.take_actions().is_empty());
    }

    #[test]
    fn autofill_gen_gating_matrix() {
        let mut b = OverlayBridge::new();
        b.autofill_on_login_started(1);
        assert_eq!(b.take_ops(), vec![]);

        // New generation while old pending -> cancel old first.
        b.autofill_on_login_started(2);
        assert_eq!(b.take_ops(), vec![(BridgeOp::CancelAutofill, None)]);
        // Old generation success cannot commit.
        b.autofill_on_login_succeeded(1);
        assert!(b.take_ops().is_empty());
        // Current generation succeeds once.
        b.autofill_on_login_succeeded(2);
        assert_eq!(b.take_ops(), vec![(BridgeOp::CommitAutofill, None)]);
        b.autofill_on_login_succeeded(2);
        assert!(b.take_ops().is_empty());

        // Failed login -> cancel once, late success ignored.
        b.autofill_on_login_started(3);
        assert!(b.take_ops().is_empty());
        b.autofill_on_login_failed(3);
        b.autofill_on_login_succeeded(3);
        assert_eq!(b.take_ops(), vec![(BridgeOp::CancelAutofill, None)]);

        // cancel_auth path cancels pending login.
        b.autofill_on_login_started(4);
        b.autofill_on_cancel_current();
        assert_eq!(b.take_ops(), vec![(BridgeOp::CancelAutofill, None)]);

        // Reset cancels and clears state.
        b.autofill_reset();
        assert_eq!(b.autofill.pending_login_gen, None);
        assert_eq!(b.take_ops(), vec![(BridgeOp::CancelAutofill, None)]);
    }

    #[test]
    fn insets_roundtrip_and_max_not_sum_in_bridge() {
        let mut b = OverlayBridge::new();
        let mut raw = [0f32; SNAPSHOT_LEN];
        raw[3] = 900.0; // ime bottom px
        raw[5] = 80.0; // systemBars top px
        raw[7] = 80.0; // systemBars bottom px
        raw[20] = 2.0;
        raw[21] = 1.0;
        raw[22] = 1.0;
        b.update_insets_px(raw, 2.0);
        assert!(b.ime_visible_from_insets);
        assert!((b.insets.ime.bottom - 450.0).abs() < 1e-4);
        assert!((b.insets.system_bars.bottom - 40.0).abs() < 1e-4);

        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 1000.0));
        let local_safe = local_page_safe_rect(&b.insets, area, true);
        assert!((local_safe.bottom() - (1000.0 - 450.0)).abs() < 1e-3);
        let viewer_safe = local_page_safe_rect(&b.insets, area, false);
        assert!((viewer_safe.bottom() - (1000.0 - 40.0)).abs() < 1e-3);
        assert_eq!(
            b.insets.ime.bottom, 450.0,
            "points snapshot must never be scaled twice"
        );
    }

    #[test]
    fn touch_rect_and_field_visibility_rules() {
        let rects = vec![Rect::from_min_max(pos2(10.0, 700.0), pos2(210.0, 760.0))];
        assert!(point_hits_rects_px(&rects, 20.0, 1410.0, 2.0));
        assert!(!point_hits_rects_px(&rects, 20.0, 1530.0, 2.0));
        assert!(!point_hits_rects_px(&rects, 100.0, 100.0, 2.0));

        let safe = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 700.0));
        assert!(!rect_visible_for_touch(
            Rect::from_min_max(pos2(10.0, 710.0), pos2(200.0, 760.0)),
            safe
        ));
        assert!(rect_visible_for_touch(
            Rect::from_min_max(pos2(10.0, 680.0), pos2(200.0, 740.0)),
            safe
        ));
    }

    #[test]
    fn repaint_delay_idle_none_and_queue_exact() {
        assert_eq!(input_repaint_delay(&RepaintNeeds::default()), None);
        assert_eq!(
            input_repaint_delay(&RepaintNeeds {
                queue_delay: Some(Duration::from_millis(40)),
                coalesce_delay: Some(Duration::from_millis(120)),
                transition_active: false,
            }),
            Some(Duration::from_millis(40))
        );
        assert_eq!(
            input_repaint_delay(&RepaintNeeds {
                queue_delay: None,
                coalesce_delay: None,
                transition_active: true,
            }),
            Some(Duration::from_millis(16))
        );
        assert_ne!(
            input_repaint_delay(&RepaintNeeds::default()),
            Some(Duration::from_millis(25))
        );
    }

    #[test]
    fn remote_bar_key_route_is_mutually_exclusive() {
        assert_eq!(
            remote_bar_key_route(5, false),
            RemoteBarKeyRoute::NativeHardware
        );
        assert_eq!(
            remote_bar_key_route(5, true),
            RemoteBarKeyRoute::NativeHardware
        );
        assert_eq!(
            remote_bar_key_route(-1, true),
            RemoteBarKeyRoute::JavaImeDelegate
        );
        assert_eq!(remote_bar_key_route(-1, false), RemoteBarKeyRoute::Neither);
        assert!(crate::input_router::java_ime_delegate_key_allowed(-1));
        assert!(!crate::input_router::java_ime_delegate_key_allowed(3));
    }

    #[test]
    fn back_commit_pulls_simulated_native_draft_into_ctx_data() {
        let context = ctx();
        let mut b = OverlayBridge::new();
        let mut form = LoginForm::default();
        let mut files = FilesPageState::default();
        let draft_id = egui::Id::new("test-rate-draft");
        b.field_egui_ids
            .insert("settings.rate.fps".into(), draft_id);
        b.mirror_mut("settings.rate.fps", "").token = 1;
        context.data_mut(|d| d.insert_temp(draft_id, String::new()));
        native_fields::simulate_native_change(&context, "settings.rate.fps", "30");
        b.pull_java_texts_now(&context, &mut form, &mut files);
        assert_eq!(
            context.data(|d| d.get_temp::<String>(draft_id)),
            Some("30".to_owned())
        );
    }
}
