//! Bundled Simplified Chinese Regular/Bold subset fonts and real Bold family.
//!
//! Embedded via `include_bytes!` from `android/native/fonts/` (no runtime file I/O
//! needed for SC glyphs). Installed once per `egui::Context`; theme `apply` only
//! changes styles/palette and never overwrites `FontDefinitions`.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

const REGULAR_KEY: &str = "noto-sc";
const BOLD_KEY: &str = "noto-sc-bold";
const SYSTEM_CJK_KEY: &str = "android-cjk";
const SYSTEM_CJK_PATH: &str = "/system/fonts/NotoSansCJK-Regular.ttc";

fn installed_flag_id() -> egui::Id {
    egui::Id::new("yonder-fonts-installed-once")
}

/// Real Bold family name shared with `ui::theme` (no `crate::fonts` dependency in
/// `ui/theme.rs` so `tools/ui-preview` does not embed the 4.6 MB subsets).
pub fn bold_family() -> FontFamily {
    crate::ui::theme::bold_family()
}

fn build_font_definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::default();

    defs.font_data.insert(
        REGULAR_KEY.to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../fonts/NotoSansSC-Regular.ttf"
        ))),
    );
    // Keep default `FontTweak` (scale 1.0): Bold file already carries heavy glyphs.
    defs.font_data.insert(
        BOLD_KEY.to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../fonts/NotoSansSC-Bold.ttf"
        ))),
    );

    // Proportional: Western + emoji first, bundled SC appended at the end, and
    // optional system TTC strictly after bundled SC as last-resort fallback.
    {
        let prop = defs
            .families
            .entry(FontFamily::Proportional)
            .or_insert_with(|| vec!["Ubuntu-Light".to_owned()]);
        if !prop.iter().any(|k| k == REGULAR_KEY) {
            prop.push(REGULAR_KEY.to_owned());
        }
    }
    if let Ok(bytes) = std::fs::read(SYSTEM_CJK_PATH) {
        if !bytes.is_empty() {
            defs.font_data.insert(
                SYSTEM_CJK_KEY.to_owned(),
                Arc::new(FontData::from_owned(bytes)),
            );
            if let Some(prop) = defs.families.get_mut(&FontFamily::Proportional) {
                prop.retain(|k| k != SYSTEM_CJK_KEY);
                prop.push(SYSTEM_CJK_KEY.to_owned());
            }
        }
    }

    // Monospace: Hack stays first; bundled SC is CJK fallback after Western fonts.
    {
        let mono = defs
            .families
            .entry(FontFamily::Monospace)
            .or_insert_with(|| vec!["Hack".to_owned()]);
        mono.retain(|k| k != REGULAR_KEY);
        mono.push(REGULAR_KEY.to_owned());
    }

    defs.families.insert(
        bold_family(),
        vec![BOLD_KEY.to_owned(), "Ubuntu-Light".to_owned()],
    );
    defs
}

/// Install embedded fonts on `ctx` at most once per `Context` (idempotent; safe
/// to call from app startup and tests). Never touches `style.text_styles`.
pub fn install_fonts(ctx: &egui::Context) {
    let flag = installed_flag_id();
    let already = ctx.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false);
    if already {
        return;
    }
    ctx.set_fonts(build_font_definitions());
    ctx.data_mut(|d| d.insert_temp(flag, true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{self, ThemeChoice};
    use egui::FontId;
    use std::path::{Path, PathBuf};

    fn warmup(ctx: &egui::Context) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |_ui| {});
        out.textures_delta.clear();
    }

    fn first_font_for_char(ctx: &egui::Context, fam: &FontFamily, c: char) -> Option<String> {
        ctx.fonts_mut(|view| {
            let mut font = view.fonts.font(fam);
            let map = font.characters();
            map.get(&c).and_then(|names| names.first()).cloned()
        })
    }

    #[test]
    fn family_lists_keep_western_first_and_bold_registered() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        install_fonts(&ctx); // second call must be a no-op
        warmup(&ctx);

        let (font_data, families) = ctx.fonts(|view| {
            let d = view.definitions();
            (d.font_data.clone(), d.families.clone())
        });
        let prop = families.get(&FontFamily::Proportional).unwrap();
        assert_eq!(
            prop[0], "Ubuntu-Light",
            "Western font must stay first: {prop:?}"
        );
        assert_ne!(prop[0], REGULAR_KEY);
        assert_ne!(prop[0], SYSTEM_CJK_KEY);
        let sc_pos = prop.iter().position(|k| k == REGULAR_KEY).unwrap();
        let ubuntu_pos = prop.iter().position(|k| k == "Ubuntu-Light").unwrap();
        assert!(sc_pos > ubuntu_pos, "noto-sc must follow Western: {prop:?}");
        if let Some(sys_pos) = prop.iter().position(|k| k == SYSTEM_CJK_KEY) {
            assert!(sc_pos < sys_pos && sys_pos == prop.len() - 1);
        } else {
            assert_eq!(sc_pos, prop.len() - 1, "noto-sc appended last: {prop:?}");
        }

        let mono = families.get(&FontFamily::Monospace).unwrap();
        assert_eq!(mono[0], "Hack");
        assert!(mono.iter().any(|k| k == REGULAR_KEY));

        let bold = families.get(&bold_family()).expect("Strong family");
        assert_eq!(bold, &vec![BOLD_KEY.to_owned(), "Ubuntu-Light".to_owned()]);
        assert!(font_data.contains_key(REGULAR_KEY));
        assert!(font_data.contains_key(BOLD_KEY));
        assert_eq!(bold_family(), theme::bold_family());
    }

    #[test]
    fn real_glyphs_non_tofu_and_western_latin_and_true_bold_face() {
        let ctx = egui::Context::default();
        theme::configure(&ctx);
        install_fonts(&ctx);
        warmup(&ctx);

        // Why not `FontsView::has_glyph`: in egui 0.36.2 `Font::has_glyph` compares
        // `resolve_face(c) != replacement_face_key`, and `replacement_face_key` is
        // the first family face supporting `U+25FB` (U+25FB). Our `noto-sc-bold`
        // subset itself contains U+25FB, so `replacement_face_key` IS `noto-sc-bold`
        // and `has_glyph` falsely returns false for every glyph drawn by the first
        // face (while `glyph_width` still returns real advances). Instead we use:
        // 1) `Font::characters()` — built directly from each TTF charmap in family
        //    fallback order (`characters().get(&c)` = Some means a real charmap
        //    entry exists, and `[0]` is the face `find_face_for_char` resolves to);
        // 2) `glyph_width` > 0 on the resolved face (real advance metrics).
        let sample = "中文简体ABC123Bold";
        let (prop_supported, bold_supported, prop_w_b, bold_w_b) = ctx.fonts_mut(|view| {
            let prop_id = FontId::proportional(16.0);
            let bold_id = FontId::new(16.0, bold_family());
            let prop_chars = view
                .fonts
                .font(&FontFamily::Proportional)
                .characters()
                .clone();
            let bold_chars = view.fonts.font(&bold_family()).characters().clone();
            for ch in sample.chars() {
                assert!(
                    prop_chars.get(&ch).is_some_and(|v| !v.is_empty()),
                    "Proportional charmap missing {ch}"
                );
                assert!(
                    bold_chars.get(&ch).is_some_and(|v| !v.is_empty()),
                    "Bold charmap missing {ch} (would render replacement tofu)"
                );
                assert!(
                    view.glyph_width(&bold_id, ch) > 0.0,
                    "Bold advance width zero for {ch}"
                );
            }
            (
                prop_chars,
                bold_chars,
                view.glyph_width(&prop_id, 'B'),
                view.glyph_width(&bold_id, 'B'),
            )
        });
        assert_ne!(
            prop_w_b, bold_w_b,
            "Bold 'B' advance must differ from Regular ('B'): real Bold metrics"
        );
        assert_eq!(
            prop_supported
                .get(&'A')
                .and_then(|v| v.first())
                .map(String::as_str),
            Some("Ubuntu-Light")
        );
        assert_eq!(
            bold_supported
                .get(&'A')
                .and_then(|v| v.first())
                .map(String::as_str),
            Some(BOLD_KEY)
        );
        assert_eq!(
            bold_supported
                .get(&'中')
                .and_then(|v| v.first())
                .map(String::as_str),
            Some(BOLD_KEY)
        );

        assert_eq!(
            first_font_for_char(&ctx, &FontFamily::Proportional, 'A').as_deref(),
            Some("Ubuntu-Light"),
            "Latin 'A' must resolve to Western Ubuntu-Light, not CJK"
        );
        for ch in "中文简体".chars() {
            assert_eq!(
                first_font_for_char(&ctx, &FontFamily::Proportional, ch).as_deref(),
                Some(REGULAR_KEY),
                "SC char {ch} must resolve to bundled noto-sc"
            );
            assert_eq!(
                first_font_for_char(&ctx, &bold_family(), ch).as_deref(),
                Some(BOLD_KEY),
                "SC char {ch} in Strong family must resolve to noto-sc-bold face"
            );
        }
        for ch in "ABC123".chars() {
            assert_eq!(
                first_font_for_char(&ctx, &bold_family(), ch).as_deref(),
                Some(BOLD_KEY),
                "ASCII char {ch} in Strong family resolves to noto-sc-bold"
            );
        }
        let bold_bytes = &include_bytes!("../fonts/NotoSansSC-Bold.ttf")[..];
        let reg_bytes = &include_bytes!("../fonts/NotoSansSC-Regular.ttf")[..];
        assert_ne!(bold_bytes, reg_bytes);
        assert!(!bold_bytes.is_empty());
    }

    #[test]
    fn install_fonts_and_theme_apply_do_not_overwrite_each_other() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        theme::apply(&ctx, ThemeChoice::Dark, 1.5, true);
        warmup(&ctx);
        assert_eq!(
            ctx.fonts(|view| view.families().contains(&bold_family())),
            true,
            "apply must not remove Strong family"
        );
        theme::configure(&ctx);
        assert!(ctx.fonts(|view| view.families().contains(&bold_family())));
        assert_eq!(
            ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size,
            theme::BODY
        );
        theme::apply(&ctx, ThemeChoice::Dark, 1.5, true);
        let body_size = ctx.style_of(ctx.theme()).text_styles[&egui::TextStyle::Body].size;
        assert_eq!(
            body_size,
            crate::metrics::scaled_font_size(theme::BODY, 1.5)
        );
        assert!(ctx.fonts_mut(|view| {
            let bold_id = FontId::new(16.0, bold_family());
            let cmap = view.fonts.font(&bold_family()).characters().clone();
            "中文Bold".chars().all(|c| {
                cmap.get(&c)
                    .is_some_and(|names| names.first().is_some_and(|n| n == BOLD_KEY))
                    && view.glyph_width(&bold_id, c) > 0.0
            })
        }));
    }

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let entries = std::fs::read_dir(dir).expect("read src dir");
        for entry in entries {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn every_strong_call_uses_bold_family() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&root, &mut files);
        assert!(files.len() > 20);
        let mut strong_hits = 0usize;
        for file in files {
            let src = std::fs::read_to_string(&file).expect("read rs");
            // Production code before first test module attribute.
            let prod = match src.find("\n#[cfg(test)]") {
                Some(idx) => &src[..idx],
                None => src.as_str(),
            };
            let lines: Vec<&str> = prod.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") || !line.contains(".strong()") {
                    continue;
                }
                // Statement chain window covers multi-line `.strong()` chains too.
                let start = i.saturating_sub(4);
                let end = (i + 5).min(lines.len());
                let chain = lines[start..end].join(" ");
                strong_hits += 1;
                assert!(
                    chain.contains(".family(") && chain.contains("bold_family_for("),
                    "bare .strong() without bold_family_for(ui.ctx()) in {}:{} -> {chain}",
                    file.display(),
                    i + 1
                );
            }
        }
        assert!(
            strong_hits >= 9,
            "expected at least 9 bold sites, got {strong_hits}"
        );
    }
}
