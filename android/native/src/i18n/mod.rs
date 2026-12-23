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
