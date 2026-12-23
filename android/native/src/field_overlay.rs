#![allow(dead_code)]
//! Pure-`std` model and protocol helpers for the native `FieldOverlay` Java bridge.
//! Text ownership stays in the native `EditText`; this module never touches JNI or egui.

use std::collections::BTreeMap;

pub const TYPE_CLASS_TEXT: i32 = 0x1;
pub const TYPE_CLASS_NUMBER: i32 = 0x2;

pub const TYPE_TEXT_VARIATION_NORMAL: i32 = 0;
pub const TYPE_TEXT_VARIATION_URI: i32 = 0x10;
/// textPassword variation (0x80); never use 0x90 TYPE_TEXT_VARIATION_VISIBLE_PASSWORD.
pub const TYPE_TEXT_VARIATION_PASSWORD: i32 = 0x80;

pub const TYPE_TEXT_FLAG_NO_SUGGESTIONS: i32 = 0x0008_0000;
pub const TYPE_NUMBER_FLAG_SIGNED: i32 = 0x0000_1000;

pub const IME_ACTION_UNSPECIFIED: i32 = 0;
pub const IME_ACTION_NEXT: i32 = 5;
pub const IME_ACTION_DONE: i32 = 6;

pub const IME_FLAG_NO_PERSONALIZED_LEARNING: i32 = 0x0100_0000;
pub const IME_FLAG_NO_FULLSCREEN: i32 = 0x0200_0000;
/// Forbidden on every spec: extract UI detaches the soft keyboard from the native field.
pub const IME_FLAG_NO_EXTRACT_UI: i32 = 0x1000_0000;

const VISIBLE_PASSWORD_VARIATION: i32 = 0x90;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    ServerUrl,
    Username,
    Password,
    GenericText,
    Numeric,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldSpec {
    pub kind: FieldKind,
    pub is_last: bool,
}

impl FieldSpec {
    pub const fn new(kind: FieldKind, is_last: bool) -> Self {
        Self { kind, is_last }
    }

    /// Android `inputType`. Password stays `textPassword` regardless of reveal state so the
    /// IME connection is not torn down when toggling the eye (reveal goes to Java showPassword).
    pub const fn android_input_type(&self) -> i32 {
        self.android_input_type_compat(false)
    }

    /// `secure_compat` is only meaningful for Password: OEM "secure password keyboards"
    /// hijack `textPassword` and can break input or composition. Compat mode presents a
    /// plain `TYPE_CLASS_TEXT | NO_SUGGESTIONS` field to the IME so ordinary keyboards work,
    /// while Java still receives `passwordMode=true` (local `PasswordTransformationMethod`
    /// masking, cut/copy blocked, and `imeOptions` still carries `NO_PERSONALIZED_LEARNING`).
    /// It never uses `VISIBLE_PASSWORD` (`0x90`).
    pub const fn android_input_type_compat(&self, secure_compat: bool) -> i32 {
        match self.kind {
            FieldKind::ServerUrl => {
                TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_URI | TYPE_TEXT_FLAG_NO_SUGGESTIONS
            }
            FieldKind::Username | FieldKind::GenericText => {
                TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_NORMAL
            }
            FieldKind::Password => {
                if secure_compat {
                    TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_NO_SUGGESTIONS
                } else {
                    TYPE_CLASS_TEXT | TYPE_TEXT_VARIATION_PASSWORD | TYPE_TEXT_FLAG_NO_SUGGESTIONS
                }
            }
            FieldKind::Numeric => TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_SIGNED,
        }
    }

    /// Android `imeOptions`: always NO_FULLSCREEN, never NO_EXTRACT_UI; Password also opts out
    /// of personalized learning (and therefore never feeds IME user dictionaries).
    pub const fn android_ime_options(&self) -> i32 {
        let action = if self.is_last {
            IME_ACTION_DONE
        } else {
            IME_ACTION_NEXT
        };
        let learning = match self.kind {
            FieldKind::Password => IME_FLAG_NO_PERSONALIZED_LEARNING,
            _ => 0,
        };
        IME_FLAG_NO_FULLSCREEN | action | learning
    }

    pub const fn autofill_hint(&self) -> Option<&'static str> {
        match self.kind {
            FieldKind::Username => Some("username"),
            FieldKind::Password => Some("password"),
            _ => None,
        }
    }
}

pub fn contains_newline(s: &str) -> bool {
    s.contains('\n') || s.contains('\r')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayEvent {
    Change(String),
    Focus(String),
    Blur(String),
    Next(String),
    Submit(String),
    NewlinePaste(String),
}

/// Parses `type\tid` with exactly one tab and a non-empty, control-char-free id.
pub fn parse_overlay_event(line: &str) -> Option<OverlayEvent> {
    let (kind, id) = line.split_once('\t')?;
    if id.is_empty() || id.contains('\t') || id.chars().any(char::is_control) {
        return None;
    }
    match kind {
        "change" => Some(OverlayEvent::Change(id.to_owned())),
        "focus" => Some(OverlayEvent::Focus(id.to_owned())),
        "blur" => Some(OverlayEvent::Blur(id.to_owned())),
        "next" => Some(OverlayEvent::Next(id.to_owned())),
        "submit" => Some(OverlayEvent::Submit(id.to_owned())),
        "newline_paste" => Some(OverlayEvent::NewlinePaste(id.to_owned())),
        _ => None,
    }
}

pub fn parse_overlay_events(lines: &[String]) -> Vec<OverlayEvent> {
    lines
        .iter()
        .filter_map(|line| parse_overlay_event(line))
        .collect()
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RectPx {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectPx {
    /// Left/top inclusive, right/bottom exclusive; non-positive size never contains a point.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.w > 0.0
            && self.h > 0.0
            && px >= self.x
            && px < self.x + self.w
            && py >= self.y
            && py < self.y + self.h
    }
}

#[derive(Debug, Default)]
pub struct FieldOverlayRects {
    inner: BTreeMap<String, RectPx>,
}

impl FieldOverlayRects {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, id: impl Into<String>, rect: RectPx) {
        self.inner.insert(id.into(), rect);
    }

    pub fn remove(&mut self, id: &str) -> Option<RectPx> {
        self.inner.remove(id)
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }

    pub fn contains_point(&self, px: f32, py: f32) -> bool {
        self.inner.values().any(|r| r.contains(px, py))
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn get(&self, id: &str) -> Option<RectPx> {
        self.inner.get(id).copied()
    }

    pub fn iter(&self) -> std::collections::btree_map::Iter<'_, String, RectPx> {
        self.inner.iter()
    }
}

/// Tracks one Autofill session per login attempt generation so commit/cancel fire at most once
/// and late or out-of-order callbacks for an old generation are ignored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutofillCoordinator {
    pub pending_login_gen: Option<u64>,
    pub committed_gen: Option<u64>,
    pub cancelled_gen: Option<u64>,
}

impl AutofillCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `gen` as pending. Returns true (need_cancel_previous) when an earlier pending
    /// login had not committed or cancelled, so the caller should run `cancelAutofill()` before
    /// continuing with the new attempt.
    pub fn on_login_started(&mut self, gen_id: u64) -> bool {
        let had_unfinished_pending = self.pending_login_gen.is_some();
        self.pending_login_gen = Some(gen_id);
        had_unfinished_pending
    }

    /// Returns true (caller should `commitAutofill()`) only once for the pending generation.
    pub fn on_login_succeeded(&mut self, gen_id: u64) -> bool {
        if self.pending_login_gen == Some(gen_id)
            && self.committed_gen != Some(gen_id)
            && self.cancelled_gen != Some(gen_id)
        {
            self.committed_gen = Some(gen_id);
            self.pending_login_gen = None;
            true
        } else {
            false
        }
    }

    /// Returns true (caller should `cancelAutofill()`) only once for the pending generation.
    pub fn on_login_failed_or_cancelled(&mut self, gen_id: u64) -> bool {
        if self.pending_login_gen == Some(gen_id)
            && self.committed_gen != Some(gen_id)
            && self.cancelled_gen != Some(gen_id)
        {
            self.cancelled_gen = Some(gen_id);
            self.pending_login_gen = None;
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.pending_login_gen = None;
        self.committed_gen = None;
        self.cancelled_gen = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [FieldKind; 5] = [
        FieldKind::ServerUrl,
        FieldKind::Username,
        FieldKind::Password,
        FieldKind::GenericText,
        FieldKind::Numeric,
    ];

    #[test]
    fn constant_input_types_exact() {
        assert_eq!(TYPE_CLASS_TEXT, 1);
        assert_eq!(TYPE_CLASS_NUMBER, 2);
        assert_eq!(TYPE_TEXT_VARIATION_NORMAL, 0);
        assert_eq!(TYPE_TEXT_VARIATION_URI, 16);
        assert_eq!(TYPE_TEXT_VARIATION_PASSWORD, 128);
        assert_ne!(TYPE_TEXT_VARIATION_PASSWORD, 0x90);
    }

    #[test]
    fn constant_input_flags_exact() {
        assert_eq!(TYPE_TEXT_FLAG_NO_SUGGESTIONS, 0x0008_0000);
        assert_eq!(TYPE_TEXT_FLAG_NO_SUGGESTIONS, 524_288);
        assert_eq!(TYPE_NUMBER_FLAG_SIGNED, 0x1000);
        assert_eq!(TYPE_NUMBER_FLAG_SIGNED, 4096);
    }

    #[test]
    fn constant_ime_actions_exact() {
        assert_eq!(IME_ACTION_UNSPECIFIED, 0);
        assert_eq!(IME_ACTION_NEXT, 5);
        assert_eq!(IME_ACTION_DONE, 6);
    }

    #[test]
    fn constant_ime_flags_exact() {
        assert_eq!(IME_FLAG_NO_PERSONALIZED_LEARNING, 16_777_216);
        assert_eq!(IME_FLAG_NO_FULLSCREEN, 33_554_432);
        assert_eq!(IME_FLAG_NO_EXTRACT_UI, 268_435_456);
    }

    #[test]
    fn server_url_input_type_and_hint() {
        let s = FieldSpec::new(FieldKind::ServerUrl, false);
        assert_eq!(s.android_input_type(), 1 | 16 | 524_288);
        assert_eq!(s.android_input_type(), 524_305);
        assert_eq!(s.autofill_hint(), None);
    }

    #[test]
    fn username_input_type_and_hint() {
        let s = FieldSpec::new(FieldKind::Username, false);
        assert_eq!(s.android_input_type(), 1);
        assert_eq!(s.autofill_hint(), Some("username"));
    }

    #[test]
    fn password_input_type_matrix() {
        for is_last in [false, true] {
            let s = FieldSpec::new(FieldKind::Password, is_last);
            let it = s.android_input_type();
            assert_eq!(it, 524_417);
            assert_eq!(it & 0x0f, TYPE_CLASS_TEXT);
            let variation = it & 0x0000_0ff0;
            assert_eq!(variation, TYPE_TEXT_VARIATION_PASSWORD);
            assert_ne!(variation, VISIBLE_PASSWORD_VARIATION);
            assert_ne!(it & TYPE_TEXT_FLAG_NO_SUGGESTIONS, 0);
        }
    }

    #[test]
    fn generic_text_and_numeric_input_types() {
        assert_eq!(
            FieldSpec::new(FieldKind::GenericText, false).android_input_type(),
            1
        );
        assert_eq!(
            FieldSpec::new(FieldKind::Numeric, true).android_input_type(),
            2 | 4096
        );
        assert_eq!(
            FieldSpec::new(FieldKind::Numeric, true).android_input_type(),
            4098
        );
        assert_eq!(
            FieldSpec::new(FieldKind::Numeric, true).autofill_hint(),
            None
        );
        assert_eq!(
            FieldSpec::new(FieldKind::GenericText, false).autofill_hint(),
            None
        );
    }

    #[test]
    fn password_autofill_hint() {
        assert_eq!(
            FieldSpec::new(FieldKind::Password, true).autofill_hint(),
            Some("password")
        );
    }

    #[test]
    fn ime_options_never_no_extract_ui_and_always_no_fullscreen() {
        for kind in ALL_KINDS {
            for is_last in [false, true] {
                let opt = FieldSpec::new(kind, is_last).android_ime_options();
                assert_eq!(opt & IME_FLAG_NO_FULLSCREEN, IME_FLAG_NO_FULLSCREEN);
                assert_eq!(opt & IME_FLAG_NO_EXTRACT_UI, 0);
            }
        }
    }

    #[test]
    fn ime_options_actions_follow_is_last() {
        for kind in ALL_KINDS {
            assert_eq!(
                FieldSpec::new(kind, false).android_ime_options() & 0xff,
                IME_ACTION_NEXT
            );
            assert_eq!(
                FieldSpec::new(kind, true).android_ime_options() & 0xff,
                IME_ACTION_DONE
            );
        }
    }

    #[test]
    fn ime_options_personalized_learning_only_password() {
        for kind in ALL_KINDS {
            let opt = FieldSpec::new(kind, false).android_ime_options();
            if kind == FieldKind::Password {
                assert_eq!(
                    opt & IME_FLAG_NO_PERSONALIZED_LEARNING,
                    IME_FLAG_NO_PERSONALIZED_LEARNING
                );
                assert_eq!(opt, 0x0100_0000 | 0x0200_0000 | 5);
            } else {
                assert_eq!(opt & IME_FLAG_NO_PERSONALIZED_LEARNING, 0);
            }
        }
    }

    #[test]
    fn secure_compat_password_input_type_variants() {
        let normal = FieldSpec::new(FieldKind::Password, true);
        assert_eq!(
            normal.android_input_type_compat(false),
            normal.android_input_type()
        );
        assert_eq!(normal.android_input_type_compat(true), 1 | 524_288);
        assert_eq!(normal.android_input_type_compat(true) & 0x0ff0, 0);
        assert_eq!(normal.android_input_type_compat(true) & 0x90, 0);
        for is_last in [false, true] {
            let s = FieldSpec::new(FieldKind::Password, is_last);
            let opt = s.android_ime_options();
            assert_ne!(opt & IME_FLAG_NO_PERSONALIZED_LEARNING, 0);
            assert_ne!(opt & IME_FLAG_NO_FULLSCREEN, 0);
            assert_eq!(opt & IME_FLAG_NO_EXTRACT_UI, 0);
        }
        assert_eq!(
            FieldSpec::new(FieldKind::ServerUrl, false).android_input_type_compat(true),
            FieldSpec::new(FieldKind::ServerUrl, false).android_input_type()
        );
    }

    #[test]
    fn contains_newline_cases() {
        assert!(contains_newline("a\nb"));
        assert!(contains_newline("a\rb"));
        assert!(contains_newline("\r\n"));
        assert!(!contains_newline(""));
        assert!(!contains_newline("normal text"));
    }

    #[test]
    fn parse_overlay_event_all_types() {
        assert_eq!(
            parse_overlay_event("change\tlogin.username"),
            Some(OverlayEvent::Change("login.username".into()))
        );
        assert_eq!(
            parse_overlay_event("focus\tf1"),
            Some(OverlayEvent::Focus("f1".into()))
        );
        assert_eq!(
            parse_overlay_event("blur\tf1"),
            Some(OverlayEvent::Blur("f1".into()))
        );
        assert_eq!(
            parse_overlay_event("next\tf1"),
            Some(OverlayEvent::Next("f1".into()))
        );
        assert_eq!(
            parse_overlay_event("submit\tf1"),
            Some(OverlayEvent::Submit("f1".into()))
        );
        assert_eq!(
            parse_overlay_event("newline_paste\tpw"),
            Some(OverlayEvent::NewlinePaste("pw".into()))
        );
    }

    #[test]
    fn parse_overlay_event_rejects_bad_input() {
        assert_eq!(parse_overlay_event(""), None);
        assert_eq!(parse_overlay_event("change"), None);
        assert_eq!(parse_overlay_event("change\t"), None);
        assert_eq!(parse_overlay_event("change\ta\tb"), None);
        assert_eq!(parse_overlay_event("change\ta\n"), None);
        assert_eq!(parse_overlay_event("change\ta\rb"), None);
        assert_eq!(parse_overlay_event("change\ta\0b"), None);
        assert_eq!(parse_overlay_event("change\tid\u{7f}"), None);
        assert_eq!(parse_overlay_event("unknown\tid"), None);
        assert_eq!(parse_overlay_event("Change\tid"), None);
        assert_eq!(parse_overlay_event("\tid"), None);
    }

    #[test]
    fn parse_overlay_event_allows_unicode_id() {
        assert_eq!(
            parse_overlay_event("focus\t字段一"),
            Some(OverlayEvent::Focus("字段一".into()))
        );
    }

    #[test]
    fn parse_overlay_events_filters_invalid_lines() {
        let lines = vec![
            "focus\ta".to_string(),
            "bad line".to_string(),
            "submit\tb".to_string(),
            "change\tc\textra".to_string(),
        ];
        assert_eq!(
            parse_overlay_events(&lines),
            vec![
                OverlayEvent::Focus("a".into()),
                OverlayEvent::Submit("b".into())
            ]
        );
    }

    #[test]
    fn rect_px_half_open_boundaries() {
        let r = RectPx {
            x: 10.0,
            y: 20.0,
            w: 30.0,
            h: 40.0,
        };
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(39.999, 59.999));
        assert!(!r.contains(40.0, 30.0));
        assert!(!r.contains(20.0, 60.0));
        assert!(!r.contains(9.999, 30.0));
        assert!(!r.contains(20.0, 19.999));
    }

    #[test]
    fn rect_px_non_positive_size_empty() {
        let z = RectPx {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 10.0,
        };
        assert!(!z.contains(0.0, 5.0));
        let n = RectPx {
            x: 0.0,
            y: 0.0,
            w: -5.0,
            h: 10.0,
        };
        assert!(!n.contains(-2.0, 5.0));
    }

    #[test]
    fn field_overlay_rects_operations() {
        let mut rects = FieldOverlayRects::new();
        assert!(rects.is_empty());
        assert_eq!(rects.len(), 0);
        rects.set(
            "a",
            RectPx {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
        );
        rects.set(
            "b",
            RectPx {
                x: 100.0,
                y: 100.0,
                w: 20.0,
                h: 20.0,
            },
        );
        assert!(!rects.is_empty());
        assert_eq!(rects.len(), 2);
        assert!(rects.contains_point(5.0, 5.0));
        assert!(rects.contains_point(110.0, 110.0));
        assert!(!rects.contains_point(50.0, 50.0));
        assert!(!rects.contains_point(10.0, 5.0));
        assert_eq!(rects.get("b").map(|r| r.w), Some(20.0));
        assert_eq!(rects.iter().count(), 2);
        assert!(rects.remove("a").is_some());
        assert!(!rects.contains_point(5.0, 5.0));
        rects.clear();
        assert!(rects.is_empty());
    }

    #[test]
    fn autofill_start_first_no_cancel_needed() {
        let mut c = AutofillCoordinator::new();
        assert!(!c.on_login_started(1));
        assert_eq!(c.pending_login_gen, Some(1));
    }

    #[test]
    fn autofill_second_start_while_pending_needs_cancel_previous() {
        let mut c = AutofillCoordinator::new();
        assert!(!c.on_login_started(1));
        assert!(c.on_login_started(2));
        assert_eq!(c.pending_login_gen, Some(2));
        // Old generation can no longer succeed or cancel.
        assert!(!c.on_login_succeeded(1));
        assert!(!c.on_login_failed_or_cancelled(1));
    }

    #[test]
    fn autofill_second_start_after_commit_no_cancel_needed() {
        let mut c = AutofillCoordinator::new();
        assert!(!c.on_login_started(1));
        assert!(c.on_login_succeeded(1));
        assert_eq!(c.pending_login_gen, None);
        assert!(!c.on_login_started(2));
    }

    #[test]
    fn autofill_success_commits_only_once() {
        let mut c = AutofillCoordinator::new();
        c.on_login_started(7);
        assert!(c.on_login_succeeded(7));
        assert_eq!(c.committed_gen, Some(7));
        assert_eq!(c.pending_login_gen, None);
        assert!(!c.on_login_succeeded(7));
        assert_eq!(c.cancelled_gen, None);
    }

    #[test]
    fn autofill_late_failure_after_success_does_not_cancel() {
        let mut c = AutofillCoordinator::new();
        c.on_login_started(7);
        assert!(c.on_login_succeeded(7));
        assert!(!c.on_login_failed_or_cancelled(7));
        assert_eq!(c.committed_gen, Some(7));
        assert_eq!(c.cancelled_gen, None);
    }

    #[test]
    fn autofill_late_success_after_failure_does_not_commit() {
        let mut c = AutofillCoordinator::new();
        c.on_login_started(9);
        assert!(c.on_login_failed_or_cancelled(9));
        assert_eq!(c.cancelled_gen, Some(9));
        assert_eq!(c.pending_login_gen, None);
        assert!(!c.on_login_succeeded(9));
        assert!(!c.on_login_failed_or_cancelled(9));
        assert_eq!(c.committed_gen, None);
    }

    #[test]
    fn autofill_unknown_gen_ignored() {
        let mut c = AutofillCoordinator::new();
        assert!(!c.on_login_succeeded(1));
        assert!(!c.on_login_failed_or_cancelled(1));
        c.on_login_started(2);
        assert!(!c.on_login_succeeded(99));
        assert_eq!(c.pending_login_gen, Some(2));
    }

    #[test]
    fn autofill_reset_clears_everything() {
        let mut c = AutofillCoordinator::new();
        c.on_login_started(1);
        c.on_login_succeeded(1);
        c.on_login_started(2);
        c.reset();
        assert_eq!(c, AutofillCoordinator::new());
        assert!(!c.on_login_succeeded(2));
        assert!(!c.on_login_failed_or_cancelled(2));
    }
}
