//! Pure-`std` bilingual string resources for the Android controller.
//!
//! Self-contained (no `crate::` or `farwing_client_core` imports) so host tests
//! and `tools/ui-preview` (via `#[path] mod i18n;`) can both compile it. Callers
//! convert `farwing_client_core::i18n::Language` with `Lang::from_lang` or a
//! two-arm match at the boundary. Business logic never compares translated
//! strings: compare enums/error codes/reasons and use these tables only to render.

#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

impl Lang {
    pub const fn is_zh(self) -> bool {
        matches!(self, Self::Zh)
    }

    pub const fn from_en(en: bool) -> Self {
        if en { Self::En } else { Self::Zh }
    }

    pub const fn tag(self) -> &'static str {
        match self {
            Self::Zh => "zh-CN",
            Self::En => "en",
        }
    }

    pub fn from_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase();
        if lower == "zh" || lower.starts_with("zh-") || lower.starts_with("zh_") {
            Self::Zh
        } else {
            Self::En
        }
    }

    /// Pick Chinese for Chinese locales, English otherwise (matches upstream policy).
    pub fn resolve_system(tag: &str) -> Self {
        Self::from_tag(tag)
    }
}

pub mod clipboard;
pub mod devices;
pub mod files;
pub mod settings;
pub mod sysmsg;
pub mod viewer;

use std::sync::atomic::{AtomicU8, Ordering};

static GLOBAL_LANG: AtomicU8 = AtomicU8::new(0);

/// Current resolved UI language (`Lang::Zh` by default). Set by `ControllerApp::sync_language`.
pub fn lang() -> Lang {
    if GLOBAL_LANG.load(Ordering::Relaxed) == 0 {
        Lang::Zh
    } else {
        Lang::En
    }
}

pub fn set_lang(lang: Lang) {
    GLOBAL_LANG.store(
        if matches!(lang, Lang::Zh) { 0 } else { 1 },
        Ordering::Relaxed,
    );
}

/// True only for canonical stored preference values.
pub fn is_valid_language_pref(s: &str) -> bool {
    matches!(s.trim(), "system" | "zh-CN" | "en")
}

/// Canonicalize any language preference to `"system"`, `"zh-CN"` or `"en"`.
pub fn normalize_language_pref(s: &str) -> &'static str {
    let t = s.trim();
    if t.eq_ignore_ascii_case("zh-cn") || t.eq_ignore_ascii_case("zh") {
        "zh-CN"
    } else if t.eq_ignore_ascii_case("en") {
        "en"
    } else {
        "system"
    }
}

/// Resolve `(language_pref, system_locale_tag)` into concrete UI `Lang`.
pub fn resolve_language(pref: &str, system_tag: &str) -> Lang {
    match normalize_language_pref(pref) {
        "zh-CN" => Lang::Zh,
        "en" => Lang::En,
        _ => Lang::resolve_system(system_tag),
    }
}

/// Cache key `(normalized_pref, effective_system_tag)`: non-`system` preferences
/// ignore `system_tag` changes so a locale change never re-applies them.
pub fn language_key_for(pref: &str, system_tag: &str) -> (String, String) {
    let p = normalize_language_pref(pref);
    let sys = if p == "system" {
        system_tag.trim().to_owned()
    } else {
        String::new()
    };
    (p.to_owned(), sys)
}

/// Pure transition decision: returns `Some(lang)` when `(pref, system_tag)` differs
/// from `last_key`, else `None`.
pub fn should_apply_language(
    last_key: Option<(&str, &str)>,
    pref: &str,
    system_tag: &str,
) -> Option<Lang> {
    let key = language_key_for(pref, system_tag);
    if last_key == Some((key.0.as_str(), key.1.as_str())) {
        None
    } else {
        Some(resolve_language(pref, system_tag))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_tags_and_resolution_are_stable() {
        assert!(Lang::Zh.is_zh());
        assert!(!Lang::En.is_zh());
        assert_eq!(Lang::from_en(true), Lang::En);
        assert_eq!(Lang::Zh.tag(), "zh-CN");
        assert_eq!(Lang::En.tag(), "en");
        assert_eq!(Lang::from_tag("zh-Hans-CN"), Lang::Zh);
        assert_eq!(Lang::from_tag("zh_CN.UTF-8"), Lang::Zh);
        assert_eq!(Lang::from_tag("en-US"), Lang::En);
        assert_eq!(Lang::from_tag("ja-JP"), Lang::En);
        assert_eq!(Lang::from_tag(""), Lang::En);
    }
}
