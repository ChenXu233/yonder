#![allow(dead_code)]
//! Pure `std + egui` registration table for native `FieldOverlay` input fields.
//!
//! Compiled both inside the APK and inside `tools/ui-preview` (which maps this
//! module via `#[path]`). It never touches JNI or Android types: `ui/*` registers
//! field descriptors into `egui::Context` temp data here, and the root-only
//! `overlay_bridge` reads the table once per frame to drive Java `FieldOverlay`.

use crate::ui::theme::pal;
use std::collections::{BTreeMap, BTreeSet};

use egui::{Color32, FontId, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};

use crate::field_overlay::{
    FieldKind, FieldSpec, IME_ACTION_DONE, IME_ACTION_NEXT, IME_FLAG_NO_FULLSCREEN,
    IME_FLAG_NO_PERSONALIZED_LEARNING, TYPE_CLASS_NUMBER, TYPE_CLASS_TEXT, TYPE_NUMBER_FLAG_SIGNED,
    TYPE_TEXT_FLAG_NO_SUGGESTIONS,
};
use crate::ui::theme;

pub const KEY_LOGIN_SERVER: &str = "login.server";
pub const KEY_LOGIN_USERNAME: &str = "login.username";
pub const KEY_LOGIN_PASSWORD: &str = "login.password";
pub const KEY_FILES_NEW_FOLDER: &str = "files.new_folder";
pub const KEY_FILES_RENAME: &str = "files.rename";

pub const TYPE_NUMBER_FLAG_DECIMAL: i32 = 0x0000_2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeFieldKind {
    ServerUrl,
    Username,
    Password,
    Numeric,
    FileName,
    GenericText,
}

/// Stable text token policy: only external/programmatic text changes bump
/// `token`; native user edits update `text` without touching `token` so the next
/// `FieldOverlay.upsert` never calls `setText` over the user's cursor/composing text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldTextSync {
    pub text: String,
    pub token: u64,
}

impl FieldTextSync {
    pub fn new(initial: &str) -> Self {
        Self {
            text: initial.to_owned(),
            token: 1,
        }
    }

    pub fn on_external(&mut self, external: &str) -> bool {
        if self.text == external {
            return false;
        }
        self.text = external.to_owned();
        self.token = self.token.wrapping_add(1).max(1);
        true
    }

    pub fn on_native(&mut self, native_text: &str) {
        self.text = native_text.to_owned();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeFieldSpec {
    pub key: String,
    pub egui_id: egui::Id,
    pub rect_pt: Rect,
    pub kind: NativeFieldKind,
    pub is_last: bool,
    pub decimal: bool,
    pub secure_compat: bool,
    pub password_mode: bool,
    pub show_password: bool,
    pub focused: bool,
    pub enabled: bool,
    pub hint: String,
    pub content_desc: String,
    pub autofill_hint: Option<String>,
    pub text_size_sp: f32,
    pub text_color: Color32,
    pub hint_color: Color32,
    pub min_value: Option<u32>,
    pub max_value: Option<u32>,
}

impl NativeFieldSpec {
    pub fn new(
        key: &str,
        egui_id: egui::Id,
        kind: NativeFieldKind,
        hint: &str,
        content_desc: &str,
    ) -> Self {
        let is_last = matches!(
            kind,
            NativeFieldKind::Password
                | NativeFieldKind::Numeric
                | NativeFieldKind::FileName
                | NativeFieldKind::GenericText
        );
        let password_mode = kind == NativeFieldKind::Password;
        let autofill_hint = match kind {
            NativeFieldKind::Username => Some("username".to_owned()),
            NativeFieldKind::Password => Some("password".to_owned()),
            _ => None,
        };
        Self {
            key: key.to_owned(),
            egui_id,
            rect_pt: Rect::NOTHING,
            kind,
            is_last,
            decimal: false,
            secure_compat: false,
            password_mode,
            show_password: false,
            focused: false,
            enabled: true,
            hint: hint.to_owned(),
            content_desc: content_desc.to_owned(),
            autofill_hint,
            text_size_sp: theme::BODY,
            text_color: pal().text,
            hint_color: pal().muted,
            min_value: None,
            max_value: None,
        }
    }

    pub fn input_type(&self) -> i32 {
        match self.kind {
            NativeFieldKind::ServerUrl => {
                FieldSpec::new(FieldKind::ServerUrl, self.is_last).android_input_type()
            }
            NativeFieldKind::Username => {
                FieldSpec::new(FieldKind::Username, self.is_last).android_input_type()
            }
            NativeFieldKind::Password => {
                // Compat mode keeps IME inputType as plain text+NO_SUGGESTIONS (avoids OEM
                // secure password keyboards hijacking the field) while `password_mode`
                // stays true so Java masks locally and blocks cut/copy.
                FieldSpec::new(FieldKind::Password, self.is_last)
                    .android_input_type_compat(self.secure_compat)
            }
            NativeFieldKind::Numeric => {
                let base = TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_SIGNED;
                if self.decimal {
                    base | TYPE_NUMBER_FLAG_DECIMAL
                } else {
                    base
                }
            }
            NativeFieldKind::FileName => TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_NO_SUGGESTIONS,
            NativeFieldKind::GenericText => {
                FieldSpec::new(FieldKind::GenericText, self.is_last).android_input_type()
            }
        }
    }

    pub fn ime_options(&self) -> i32 {
        let action = if self.is_last {
            IME_ACTION_DONE
        } else {
            IME_ACTION_NEXT
        };
        let learning = if self.kind == NativeFieldKind::Password || self.password_mode {
            IME_FLAG_NO_PERSONALIZED_LEARNING
        } else {
            0
        };
        IME_FLAG_NO_FULLSCREEN | action | learning
    }

    pub fn autofill_hint_java(&self) -> String {
        self.autofill_hint.clone().unwrap_or_default()
    }

    pub fn is_numeric(&self) -> bool {
        self.kind == NativeFieldKind::Numeric
    }
}

/// Numeric rate key naming rule: stable ASCII, independent of localized suffix spacing.
pub fn numeric_field_key(unit: &str) -> String {
    if unit.contains("Mbps") {
        return "settings.rate.mbps".to_owned();
    }
    if unit.contains("FPS") {
        return "settings.rate.fps".to_owned();
    }
    let clean: String = unit
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("settings.rate.{clean}")
}

pub fn next_enabled_key(specs: &[NativeFieldSpec], current_key: &str) -> Option<String> {
    let pos = specs.iter().position(|s| s.key == current_key)?;
    specs
        .iter()
        .skip(pos + 1)
        .find(|s| s.enabled)
        .map(|s| s.key.clone())
}

/// Pure numeric validation: out-of-range or non-integer keeps the draft and
/// returns a localized reason with the allowed range (never silent clamp).
pub fn numeric_draft_error(draft: &str, min: u32, max: u32, lang_en: bool) -> Option<String> {
    match draft.trim().parse::<u32>() {
        Ok(n) if n >= min && n <= max => None,
        _ => Some(if lang_en {
            format!("Enter a whole number in {min}–{max} (draft kept)")
        } else {
            format!("请输入 {min}–{max} 之间的整数（已保留草稿）")
        }),
    }
}

// ------------------------------------------------------------------ egui ctx data slots

fn id_frame_specs() -> egui::Id {
    egui::Id::new("w09-native-field-specs")
}
fn id_frame_rects() -> egui::Id {
    egui::Id::new("w09-native-field-rects")
}
fn id_extra_rects() -> egui::Id {
    egui::Id::new("w09-extra-touch-rects")
}
fn id_focus_requests() -> egui::Id {
    egui::Id::new("w09-native-focus-requests")
}
fn id_focused_keys() -> egui::Id {
    egui::Id::new("w09-native-focused-keys")
}
fn id_scroll_targets() -> egui::Id {
    egui::Id::new("w09-native-scroll-targets")
}
fn id_native_active() -> egui::Id {
    egui::Id::new("w09-native-overlay-active")
}
fn id_sim_text() -> egui::Id {
    egui::Id::new("w09-native-sim-text")
}
fn id_draft_open() -> egui::Id {
    egui::Id::new("w09-native-draft-open-keys")
}
fn id_hud_margins() -> egui::Id {
    egui::Id::new("w09-hud-safe-margins")
}
fn id_lang_en() -> egui::Id {
    egui::Id::new("w09-native-lang-en")
}
fn id_rate_draft_specs() -> egui::Id {
    egui::Id::new("w09-rate-draft-specs")
}

fn per_key_id(prefix: &str, key: &str) -> egui::Id {
    egui::Id::new(prefix).with(key)
}

pub fn begin_frame(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.insert_temp(id_frame_specs(), Vec::<NativeFieldSpec>::new());
        d.insert_temp(id_frame_rects(), Vec::<egui::Rect>::new());
        d.insert_temp(id_extra_rects(), Vec::<egui::Rect>::new());
    });
}

pub fn set_lang_en(ctx: &egui::Context, en: bool) {
    ctx.data_mut(|d| d.insert_temp(id_lang_en(), en));
}

pub fn lang_en(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id_lang_en()).unwrap_or(false))
}

/// Open numeric draft descriptor for link-copy pre-commit (`copy_link`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateDraftSpec {
    pub key: String,
    pub draft_id: egui::Id,
    pub min: u32,
    pub max: u32,
    pub unit: String,
}

pub fn set_rate_draft_spec(ctx: &egui::Context, spec: Option<RateDraftSpec>, key: &str) {
    ctx.data_mut(|d| {
        let mut map = d
            .get_temp::<BTreeMap<String, RateDraftSpec>>(id_rate_draft_specs())
            .unwrap_or_default();
        match spec {
            Some(s) => {
                map.insert(s.key.clone(), s);
            }
            None => {
                map.remove(key);
            }
        }
        d.insert_temp(id_rate_draft_specs(), map);
    });
}

pub fn rate_draft_specs(ctx: &egui::Context) -> Vec<RateDraftSpec> {
    ctx.data(|d| {
        d.get_temp::<BTreeMap<String, RateDraftSpec>>(id_rate_draft_specs())
            .unwrap_or_default()
            .into_values()
            .collect()
    })
}

pub fn set_native_active(ctx: &egui::Context, active: bool) {
    ctx.data_mut(|d| d.insert_temp(id_native_active(), active));
}

pub fn native_active(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id_native_active()).unwrap_or(false))
}

pub fn set_native_focused_keys(ctx: &egui::Context, keys: &BTreeSet<String>) {
    ctx.data_mut(|d| d.insert_temp(id_focused_keys(), keys.clone()));
}

pub fn is_native_focused(ctx: &egui::Context, key: &str) -> bool {
    ctx.data(|d| {
        d.get_temp::<BTreeSet<String>>(id_focused_keys())
            .is_some_and(|s| s.contains(key))
    })
}

pub fn set_scroll_targets(ctx: &egui::Context, keys: &BTreeSet<String>) {
    ctx.data_mut(|d| d.insert_temp(id_scroll_targets(), keys.clone()));
}

pub fn request_focus(ctx: &egui::Context, key: &str) {
    ctx.data_mut(|d| {
        let mut list = d
            .get_temp::<Vec<String>>(id_focus_requests())
            .unwrap_or_default();
        if !list.iter().any(|k| k == key) {
            list.push(key.to_owned());
        }
        d.insert_temp(id_focus_requests(), list);
    });
    ctx.request_repaint();
}

pub fn take_focus_requests(ctx: &egui::Context) -> Vec<String> {
    ctx.data_mut(|d| {
        d.remove_temp::<Vec<String>>(id_focus_requests())
            .unwrap_or_default()
    })
}

pub fn request_commit(ctx: &egui::Context, key: &str) {
    ctx.data_mut(|d| d.insert_temp(per_key_id("w09-commit", key), true));
}

pub fn take_commit(ctx: &egui::Context, key: &str) -> bool {
    ctx.data_mut(|d| {
        d.remove_temp::<bool>(per_key_id("w09-commit", key))
            .unwrap_or(false)
    })
}

pub fn request_files_confirm(ctx: &egui::Context, key: &str) {
    ctx.data_mut(|d| d.insert_temp(per_key_id("w09-files-confirm", key), true));
}

pub fn take_files_confirm(ctx: &egui::Context, key: &str) -> bool {
    ctx.data_mut(|d| {
        d.remove_temp::<bool>(per_key_id("w09-files-confirm", key))
            .unwrap_or(false)
    })
}

pub fn request_hide_ime(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("w09-request-hide-ime"), true));
}

pub fn take_hide_ime(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| {
        d.remove_temp::<bool>(egui::Id::new("w09-request-hide-ime"))
            .unwrap_or(false)
    })
}

pub fn set_field_error(ctx: &egui::Context, key: &str, msg: &str) {
    ctx.data_mut(|d| d.insert_temp(per_key_id("w09-field-error", key), msg.to_owned()));
}

pub fn field_error(ctx: &egui::Context, key: &str) -> String {
    ctx.data(|d| {
        d.get_temp::<String>(per_key_id("w09-field-error", key))
            .unwrap_or_default()
    })
}

pub fn clear_field_error(ctx: &egui::Context, key: &str) {
    set_field_error(ctx, key, "");
}

pub fn set_native_draft_open(ctx: &egui::Context, key: &str, open: bool) {
    ctx.data_mut(|d| {
        let mut set = d
            .get_temp::<BTreeSet<String>>(id_draft_open())
            .unwrap_or_default();
        if open {
            set.insert(key.to_owned());
        } else {
            set.remove(key);
        }
        d.insert_temp(id_draft_open(), set);
    });
}

pub fn is_native_draft_open(ctx: &egui::Context, key: &str) -> bool {
    ctx.data(|d| {
        d.get_temp::<BTreeSet<String>>(id_draft_open())
            .is_some_and(|s| s.contains(key))
    })
}

pub fn set_extra_block_rects(ctx: &egui::Context, rects: Vec<Rect>) {
    ctx.data_mut(|d| d.insert_temp(id_extra_rects(), rects));
}

pub fn all_touch_block_rects(ctx: &egui::Context) -> Vec<Rect> {
    ctx.data(|d| {
        let mut out = d
            .get_temp::<Vec<Rect>>(id_frame_rects())
            .unwrap_or_default();
        out.extend(
            d.get_temp::<Vec<Rect>>(id_extra_rects())
                .unwrap_or_default(),
        );
        out
    })
}

/// Test/preview-only injection of a native `change` before widgets draw; the
/// widget slot consumes it into its own `&mut String` exactly like a Java mirror.
pub fn simulate_native_change(ctx: &egui::Context, key: &str, text: &str) {
    ctx.data_mut(|d| {
        let mut map = d
            .get_temp::<BTreeMap<String, String>>(id_sim_text())
            .unwrap_or_default();
        map.insert(key.to_owned(), text.to_owned());
        d.insert_temp(id_sim_text(), map);
    });
    ctx.request_repaint();
}

pub fn take_simulated_text(ctx: &egui::Context, key: &str) -> Option<String> {
    ctx.data_mut(|d| {
        let mut map = d
            .get_temp::<BTreeMap<String, String>>(id_sim_text())
            .unwrap_or_default();
        let out = map.remove(key);
        d.insert_temp(id_sim_text(), map);
        out
    })
}

pub fn frame_specs(ctx: &egui::Context) -> Vec<NativeFieldSpec> {
    ctx.data(|d| {
        d.get_temp::<Vec<NativeFieldSpec>>(id_frame_specs())
            .unwrap_or_default()
    })
}

pub fn set_hud_margins(ctx: &egui::Context, bottom_pt: f32, left_pt: f32, right_pt: f32) {
    ctx.data_mut(|d| d.insert_temp(id_hud_margins(), [bottom_pt, left_pt, right_pt]));
}

pub fn hud_margins(ctx: &egui::Context) -> (f32, f32, f32) {
    let m = ctx.data(|d| d.get_temp::<[f32; 3]>(id_hud_margins()).unwrap_or([0.0; 3]));
    (m[0].max(0.0), m[1].max(0.0), m[2].max(0.0))
}

pub fn hud_safe_area(area: Rect, bottom_pt: f32, left_pt: f32, right_pt: f32) -> Rect {
    let l = (area.left() + left_pt.max(0.0)).min(area.right());
    let r = (area.right() - right_pt.max(0.0)).max(l);
    let b = (area.bottom() - bottom_pt.max(0.0)).max(area.top());
    Rect::from_min_max(pos2(l, area.top()), pos2(r, b))
}

/// Minimal translation (size unchanged) moving `rect` inside `safe`.
pub fn clamp_rect_translation(rect: &mut Rect, safe: Rect) {
    let mut dx = 0.0;
    if rect.right() > safe.right() {
        dx = safe.right() - rect.right();
    }
    if rect.left() + dx < safe.left() {
        dx = safe.left() - rect.left();
    }
    let mut dy = 0.0;
    if rect.bottom() > safe.bottom() {
        dy = safe.bottom() - rect.bottom();
    }
    if rect.top() + dy < safe.top() {
        dy = safe.top() - rect.top();
    }
    *rect = rect.translate(vec2(dx, dy));
}

pub fn clamp_opt_rect(slot: &mut Option<Rect>, safe: Rect) {
    if let Some(r) = slot.as_mut() {
        clamp_rect_translation(r, safe);
    }
}

/// Allocates the egui slot rectangle and paints only the field frame/background
/// (plus hint only when native overlay is inactive, e.g. `ui-preview`/host tests),
/// never text or caret in native mode, and records the descriptor for the bridge.
pub fn register_field(ui: &mut egui::Ui, size: Vec2, mut spec: NativeFieldSpec) -> egui::Response {
    // Explicit widget id (`spec.egui_id`) via `interact` (not auto-id): egui focus
    // (`memory.focused()`) and native focus stay aligned on a real widget id.
    let (_auto_id, rect) = ui.allocate_space(size);
    let response = ui.interact(rect, spec.egui_id, Sense::click());
    spec.rect_pt = rect;
    let key = spec.key.clone();
    let hint = spec.hint.clone();
    let enabled = spec.enabled;
    let focused = spec.focused || is_native_focused(ui.ctx(), &key) || response.has_focus();

    if ui.is_rect_visible(rect) {
        let painter = ui.painter().with_clip_rect(rect);
        painter.rect_filled(rect, theme::CONTROL_RADIUS, pal().sidebar);
        painter.rect_stroke(
            rect,
            theme::CONTROL_RADIUS,
            Stroke::new(
                if focused { 1.5 } else { 1.0 },
                if focused {
                    pal().accent_light
                } else {
                    pal().line
                },
            ),
            StrokeKind::Inside,
        );
        if !native_active(ui.ctx()) && !hint.is_empty() {
            painter.text(
                pos2(rect.left() + 12.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                hint,
                FontId::proportional(theme::BODY),
                pal().muted,
            );
        }
    }
    if response.clicked() && enabled {
        request_focus(ui.ctx(), &key);
    }
    if ui.ctx().data(|d| {
        d.get_temp::<BTreeSet<String>>(id_scroll_targets())
            .is_some_and(|s| s.contains(&key))
    }) {
        response.scroll_to_me(Some(egui::Align::Center));
    }

    ui.ctx().data_mut(|d| {
        let mut specs = d
            .get_temp::<Vec<NativeFieldSpec>>(id_frame_specs())
            .unwrap_or_default();
        if let Some(existing) = specs.iter_mut().find(|s| s.key == key) {
            *existing = spec.clone();
        } else {
            specs.push(spec.clone());
        }
        d.insert_temp(id_frame_specs(), specs);

        let mut rects = d
            .get_temp::<Vec<Rect>>(id_frame_rects())
            .unwrap_or_default();
        rects.push(rect);
        d.insert_temp(id_frame_rects(), rects);
    });
    response
}

// ------------------------------------------------------------------ unit tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field_overlay::{IME_FLAG_NO_EXTRACT_UI, TYPE_TEXT_VARIATION_PASSWORD};
    use egui::Pos2;

    fn spec_of(kind: NativeFieldKind) -> NativeFieldSpec {
        NativeFieldSpec::new("test.key", egui::Id::new("test"), kind, "hint", "desc")
    }

    #[test]
    fn field_text_token_only_bumps_on_external_change() {
        let mut s = FieldTextSync::new("abc");
        let t0 = s.token;
        s.on_native("abcd");
        assert_eq!(s.text, "abcd");
        assert_eq!(s.token, t0, "user typing must never bump token");
        assert!(s.on_external("reset"));
        assert_eq!(s.text, "reset");
        assert!(s.token > t0, "external change must bump token");
        let t1 = s.token;
        assert!(!s.on_external("reset"));
        assert_eq!(s.token, t1, "same external value does not bump token again");
    }

    #[test]
    fn input_type_and_autofill_matrix() {
        assert_eq!(
            spec_of(NativeFieldKind::ServerUrl).input_type(),
            1 | 16 | 524_288
        );
        assert_eq!(spec_of(NativeFieldKind::Username).input_type(), 1);
        let pw = spec_of(NativeFieldKind::Password);
        assert_eq!(pw.input_type(), 0x80081);
        assert_ne!(pw.input_type() & 0x0ff0, 0x90);
        assert_eq!(pw.autofill_hint_java(), "password");
        assert_eq!(
            spec_of(NativeFieldKind::Username).autofill_hint_java(),
            "username"
        );
        assert_eq!(spec_of(NativeFieldKind::ServerUrl).autofill_hint_java(), "");
        assert_eq!(spec_of(NativeFieldKind::FileName).input_type(), 524_289);
        assert_eq!(spec_of(NativeFieldKind::Numeric).input_type(), 4098);
        let mut dec = spec_of(NativeFieldKind::Numeric);
        dec.decimal = true;
        assert_eq!(dec.input_type(), 4098 | 8192);
    }

    #[test]
    fn secure_compat_password_keeps_local_mask_without_visible_password() {
        let mut pw = spec_of(NativeFieldKind::Password);
        pw.secure_compat = true;
        assert!(
            pw.password_mode,
            "local mask must stay enabled in compat mode"
        );
        assert_eq!(
            pw.input_type(),
            TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_NO_SUGGESTIONS
        );
        assert_eq!(pw.input_type() & 0x0ff0, 0);
        assert_eq!(pw.input_type() & TYPE_TEXT_VARIATION_PASSWORD, 0);
        let opts = pw.ime_options();
        assert_ne!(opts & IME_FLAG_NO_PERSONALIZED_LEARNING, 0);
        assert_eq!(opts & IME_FLAG_NO_EXTRACT_UI, 0);
    }

    #[test]
    fn ime_options_next_done_and_no_fullscreen_only() {
        for kind in [NativeFieldKind::ServerUrl, NativeFieldKind::Username] {
            let s = spec_of(kind);
            assert_eq!(s.ime_options() & 0xff, IME_ACTION_NEXT);
            assert_ne!(s.ime_options() & IME_FLAG_NO_FULLSCREEN, 0);
            assert_eq!(s.ime_options() & IME_FLAG_NO_EXTRACT_UI, 0);
        }
        for kind in [
            NativeFieldKind::Password,
            NativeFieldKind::Numeric,
            NativeFieldKind::FileName,
        ] {
            let s = spec_of(kind);
            assert_eq!(s.ime_options() & 0xff, IME_ACTION_DONE);
            assert_eq!(s.ime_options() & IME_FLAG_NO_EXTRACT_UI, 0);
        }
    }

    #[test]
    fn numeric_key_names_and_error_messages() {
        assert_eq!(numeric_field_key(" Mbps"), "settings.rate.mbps");
        assert_eq!(numeric_field_key(" FPS"), "settings.rate.fps");
        assert!(numeric_draft_error("20", 1, 500, false).is_none());
        let low = numeric_draft_error("0", 1, 500, false).unwrap();
        assert!(low.contains('1') && low.contains("500"));
        assert!(numeric_draft_error("999", 1, 500, false).is_some());
        assert!(numeric_draft_error("abc", 1, 500, false).is_some());
        assert!(numeric_draft_error("", 0, 240, true).is_some());
    }

    #[test]
    fn registration_preserves_order_and_next_skips_disabled() {
        let ctx = egui::Context::default();
        begin_frame(&ctx);
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input.clone(), |ui| {
            for (k, enabled) in [("a", true), ("b", false), ("c", true)] {
                let mut s = spec_of(NativeFieldKind::GenericText);
                s.key = k.into();
                s.enabled = enabled;
                register_field(ui, vec2(300.0, 48.0), s);
            }
        });
        out.textures_delta.clear();
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0)));
        let specs = frame_specs(&ctx);
        assert_eq!(
            specs.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert_eq!(next_enabled_key(&specs, "a"), Some("c".into()));
        assert_eq!(next_enabled_key(&specs, "c"), None);
        assert!(next_enabled_key(&specs, "missing").is_none());
        assert_eq!(all_touch_block_rects(&ctx).len(), 3);
    }

    #[test]
    fn focus_and_simulated_queues_take_once() {
        let ctx = egui::Context::default();
        request_focus(&ctx, "k1");
        request_focus(&ctx, "k1");
        assert_eq!(take_focus_requests(&ctx), vec!["k1".to_owned()]);
        assert!(take_focus_requests(&ctx).is_empty());
        simulate_native_change(&ctx, "k2", "typed");
        assert_eq!(take_simulated_text(&ctx, "k2"), Some("typed".into()));
        assert_eq!(take_simulated_text(&ctx, "k2"), None);
        set_field_error(&ctx, "k", "bad");
        assert_eq!(field_error(&ctx, "k"), "bad");
        clear_field_error(&ctx, "k");
        assert_eq!(field_error(&ctx, "k"), "");
        request_commit(&ctx, "k");
        assert!(take_commit(&ctx, "k"));
        assert!(!take_commit(&ctx, "k"));
    }

    #[test]
    fn hud_safe_area_and_clamp_translation() {
        let area = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 800.0));
        let safe = hud_safe_area(area, 60.0, 30.0, 40.0);
        assert_eq!(safe.left(), 30.0);
        assert_eq!(safe.right(), 360.0);
        assert_eq!(safe.bottom(), 740.0);
        let mut r = Rect::from_min_size(pos2(340.0, 720.0), vec2(40.0, 50.0));
        clamp_rect_translation(&mut r, safe);
        assert_eq!(r.size(), vec2(40.0, 50.0));
        assert!(safe.contains_rect(r));
        assert!((r.right() - 360.0).abs() < 1e-4);
        assert!((r.bottom() - 740.0).abs() < 1e-4);
    }
}
