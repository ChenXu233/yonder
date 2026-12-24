//! W-14 P3 i18n tests: `prefs.language` and language resolution, `sync_language`
//! caching, settings language row persistence without session reconnect, zero
//! Chinese business comparisons, zero non-test CJK literals in core UI sources,
//! EN table/`fmt_*` hygiene, and the Rust -> Java `UiStrings` language switch chain.
//!
//! Parallel-safety rule: tests here NEVER switch process-global language to `En`.
//! `sync_language_with` tests only pass `"system"` with `"zh-CN"` or `"zh-CN"` (both
//! resolve to `Lang::Zh` / `Language::ZhCn`, matching the process default).

use std::sync::Arc;

use egui::{Pos2, Rect, Shape, vec2};

use crate::fonts;
use crate::i18n::{self, Lang};
use crate::prefs::{Preferences, Store};
use crate::ui::controls;
use crate::ui::settings;
use crate::ui::theme;

// ---------------------------------------------------------------------------
// Rust source scanner helpers (length-preserving; comments/strings/chars aware)
// ---------------------------------------------------------------------------

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn raw_string_hashes(b: &[u8], i: usize) -> Option<usize> {
    if b[i] != b'r' || (i > 0 && is_ident_byte(b[i - 1])) {
        return None;
    }
    let mut j = i + 1;
    let mut hashes = 0;
    while j < b.len() && b[j] == b'#' && hashes < 16 {
        hashes += 1;
        j += 1;
    }
    if j < b.len() && b[j] == b'"' {
        Some(hashes)
    } else {
        None
    }
}

fn raw_string_end(src: &str, i: usize, hashes: usize) -> usize {
    let b = src.as_bytes();
    let mut j = i + 1 + hashes + 1;
    while j < b.len() {
        if b[j] == b'"' {
            let mut ok = true;
            for h in 0..hashes {
                if j + 1 + h >= b.len() || b[j + 1 + h] != b'#' {
                    ok = false;
                    break;
                }
            }
            if ok {
                return j + 1 + hashes;
            }
        }
        j += 1;
    }
    b.len()
}

fn normal_string_end(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\\' {
            j = (j + 2).min(b.len());
            continue;
        }
        if b[j] == b'"' {
            return j + 1;
        }
        j += 1;
    }
    b.len()
}

fn char_literal_end(src: &str, i: usize) -> Option<usize> {
    let b = src.as_bytes();
    if i + 2 >= b.len() || b[i] != b'\'' {
        return None;
    }
    if b[i + 1] == b'\\' {
        if i + 3 < b.len() && b[i + 2] == b'u' && b[i + 3] == b'{' {
            let mut k = i + 4;
            while k < b.len() && b[k] != b'}' && b[k] != b'\n' {
                k += 1;
            }
            if k < b.len() && b[k] == b'}' && k + 1 < b.len() && b[k + 1] == b'\'' {
                return Some(k + 2);
            }
            return None;
        }
        if b[i + 2] == b'x' {
            if i + 4 < b.len() && b[i + 4] == b'\'' {
                return Some(i + 5);
            }
            return None;
        }
        if b[i + 3] == b'\'' {
            return Some(i + 4);
        }
        return None;
    }
    let ch = src.get(i + 1..)?.chars().next()?;
    if ch == '\n' || ch == '\r' {
        return None;
    }
    let close = i + 1 + ch.len_utf8();
    if close < b.len() && b[close] == b'\'' {
        return Some(close + 1);
    }
    None
}

fn block_comment_end(src: &str, i: usize) -> usize {
    let b = src.as_bytes();
    let mut depth = 1usize;
    let mut j = i + 2;
    while j < b.len() && depth > 0 {
        if j + 1 < b.len() && b[j] == b'/' && b[j + 1] == b'*' {
            depth += 1;
            j += 2;
            continue;
        }
        if j + 1 < b.len() && b[j] == b'*' && b[j + 1] == b'/' {
            depth -= 1;
            j += 2;
            continue;
        }
        j += 1;
    }
    j
}

fn line_comment_end(src: &str, i: usize) -> usize {
    match src[i..].find('\n') {
        Some(k) => i + k,
        None => src.len(),
    }
}

fn blank_range(out: &mut [u8], a: usize, b: usize) {
    for k in a..b {
        if out[k] != b'\n' {
            out[k] = b' ';
        }
    }
}

fn blank_noncode(src: &str) -> Vec<u8> {
    let b = src.as_bytes();
    let n = b.len();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < n {
        if i + 1 < n && b[i] == b'/' && b[i + 1] == b'/' {
            let j = line_comment_end(src, i);
            blank_range(&mut out, i, j);
            i = j;
            continue;
        }
        if i + 1 < n && b[i] == b'/' && b[i + 1] == b'*' {
            let j = block_comment_end(src, i);
            blank_range(&mut out, i, j);
            i = j;
            continue;
        }
        if let Some(h) = raw_string_hashes(b, i) {
            let j = raw_string_end(src, i, h);
            blank_range(&mut out, i, j);
            i = j;
            continue;
        }
        if b[i] == b'"' {
            let j = normal_string_end(src, i);
            blank_range(&mut out, i, j);
            i = j;
            continue;
        }
        if b[i] == b'\'' {
            if let Some(j) = char_literal_end(src, i) {
                blank_range(&mut out, i, j);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn find_close_token(st: &[u8], open: usize, ob: u8, cb: u8) -> usize {
    let mut d = 0usize;
    let mut p = open;
    while p < st.len() {
        if st[p] == ob {
            d += 1;
        } else if st[p] == cb {
            assert!(d > 0, "unbalanced closing delimiter at {p}");
            d -= 1;
            if d == 0 {
                return p;
            }
        }
        p += 1;
    }
    panic!("unclosed delimiter {} at {}", ob as char, open);
}

fn is_test_attr(src: &str, st: &[u8], i: usize) -> Option<usize> {
    if st[i] != b'#' {
        return None;
    }
    let mut k = i + 1;
    while k < st.len() && (st[k] as char).is_ascii_whitespace() {
        k += 1;
    }
    if k < st.len() && st[k] == b'!' {
        return None;
    }
    if k >= st.len() || st[k] != b'[' {
        return None;
    }
    let close = find_close_token(st, k, b'[', b']');
    let compact: String = src[i..=close]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if compact == "#[cfg(test)]" || compact == "#[test]" {
        Some(close + 1)
    } else {
        None
    }
}

fn skip_ws_bytes(st: &[u8], mut p: usize) -> usize {
    while p < st.len() && (st[p] as char).is_ascii_whitespace() {
        p += 1;
    }
    p
}

/// Blank `#[cfg(test)]` and `#[test]` items (mods, fns, consts, struct fields,
/// enum variants, etc.) while preserving byte length and all non-test code.
fn strip_cfg_test_modules(src: &str) -> String {
    let st = blank_noncode(src);
    let mut out = src.as_bytes().to_vec();
    let n = src.len();
    let mut i = 0;
    while i < n {
        if st[i] == b'#' {
            if let Some(after_attr) = is_test_attr(src, &st, i) {
                let mut j = skip_ws_bytes(&st, after_attr);
                loop {
                    if j < n && st[j] == b'#' {
                        let mut k = j + 1;
                        while k < n && (st[k] as char).is_ascii_whitespace() {
                            k += 1;
                        }
                        if k < n && st[k] == b'[' {
                            let c = find_close_token(&st, k, b'[', b']');
                            j = skip_ws_bytes(&st, c + 1);
                            continue;
                        }
                    }
                    break;
                }
                let (mut dp, mut db, mut da) = (0i32, 0i32, 0i32);
                let mut p = j;
                let mut end = n;
                while p < n {
                    let c = st[p];
                    if (c as char).is_ascii_whitespace() {
                        p += 1;
                        continue;
                    }
                    if (c == b'-' || c == b'=') && p + 1 < n && st[p + 1] == b'>' {
                        p += 2;
                        continue;
                    }
                    match c {
                        b'(' => dp += 1,
                        b')' => dp -= 1,
                        b'[' => db += 1,
                        b']' => db -= 1,
                        b'<' => da += 1,
                        b'>' if da > 0 => da -= 1,
                        _ => {}
                    }
                    if dp == 0 && db == 0 && da == 0 {
                        if c == b';' || c == b',' {
                            end = p + 1;
                            break;
                        }
                        if c == b'{' {
                            let close_b = find_close_token(&st, p, b'{', b'}');
                            end = close_b + 1;
                            break;
                        }
                    }
                    p += 1;
                }
                assert!(end <= n && end > i, "invalid test item span {i}..{end}");
                blank_range(&mut out, i, end);
                i = end;
                continue;
            }
        }
        i += 1;
    }
    String::from_utf8(out).expect("blanking preserves UTF-8")
}

fn block_from_anchor<'a>(src: &'a str, anchor: &str) -> &'a str {
    let pos = src
        .find(anchor)
        .unwrap_or_else(|| panic!("missing anchor {anchor}"));
    let ob = pos + src[pos..].find('{').expect("anchor has a block");
    let st = blank_noncode(src);
    let cb = find_close_token(&st, ob, b'{', b'}');
    &src[pos..=cb]
}

fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// Extract non-test, non-comment string literals containing CJK characters.
/// Returns `(line_no, literal_inner)` and skips `log::` lines defensively.
fn non_test_cjk_literals(src: &str) -> Vec<(usize, String)> {
    let stripped = strip_cfg_test_modules(src);
    let mut out = Vec::new();
    let mut i = 0;
    let n = stripped.len();
    while i < n {
        if stripped[i..].starts_with("//") {
            i = line_comment_end(&stripped, i);
            continue;
        }
        if stripped[i..].starts_with("/*") {
            i = block_comment_end(&stripped, i);
            continue;
        }
        let b = stripped.as_bytes();
        if let Some(h) = raw_string_hashes(b, i) {
            let end = raw_string_end(&stripped, i, h);
            let inner_start = i + 1 + h + 1;
            let inner_end = end - 1 - h;
            let val = &stripped[inner_start..inner_end];
            if has_cjk(val) {
                push_cjk_hit(&stripped, i, val, &mut out);
            }
            i = end;
            continue;
        }
        if b[i] == b'"' {
            let end = normal_string_end(&stripped, i);
            let val = &stripped[i + 1..end.saturating_sub(1)];
            if has_cjk(val) {
                push_cjk_hit(&stripped, i, val, &mut out);
            }
            i = end;
            continue;
        }
        if b[i] == b'\'' {
            if let Some(end) = char_literal_end(&stripped, i) {
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn push_cjk_hit(text: &str, pos: usize, val: &str, out: &mut Vec<(usize, String)>) {
    let line_no = text[..pos].bytes().filter(|&c| c == b'\n').count() + 1;
    let ls = text[..pos].rfind('\n').map_or(0, |k| k + 1);
    let le = text[pos..].find('\n').map_or(text.len(), |k| pos + k);
    let line_txt = &text[ls..le];
    if !line_txt.contains("log::") {
        out.push((line_no, val.to_owned()));
    }
}

fn string_literals_in_code(code: &str) -> Vec<String> {
    let mut vals = Vec::new();
    let mut i = 0;
    let n = code.len();
    while i < n {
        if code[i..].starts_with("//") {
            i = line_comment_end(code, i);
            continue;
        }
        if code[i..].starts_with("/*") {
            i = block_comment_end(code, i);
            continue;
        }
        let b = code.as_bytes();
        if let Some(h) = raw_string_hashes(b, i) {
            let end = raw_string_end(code, i, h);
            vals.push(code[i + 1 + h + 1..end - 1 - h].to_owned());
            i = end;
            continue;
        }
        if b[i] == b'"' {
            let end = normal_string_end(code, i);
            vals.push(code[i + 1..end.saturating_sub(1)].to_owned());
            i = end;
            continue;
        }
        if b[i] == b'\'' {
            if let Some(end) = char_literal_end(code, i) {
                i = end;
                continue;
            }
        }
        i += 1;
    }
    vals
}

fn read_src(rel: &str) -> String {
    let path = format!("{}/src/{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn assert_en_clean(s: &str) {
    assert!(!s.is_empty(), "en string is empty");
    assert!(s.is_ascii(), "en string not pure ASCII: {s:?}");
    for c in s.chars() {
        let o = c as u32;
        assert!(
            !(0x4e00..=0x9fff).contains(&o)
                && !(0x3000..=0x303f).contains(&o)
                && !(0xff00..=0xffef).contains(&o),
            "en string has CJK/fullwidth char {c:?}: {s:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 1-2. prefs.language default, serde, normalization, Store persistence
// ---------------------------------------------------------------------------

#[test]
fn prefs_language_default_serde_and_set_choice_normalization() {
    let p = Preferences::default();
    assert_eq!(p.language, "system");
    assert_eq!(p.language_pref(), "system");

    let from_empty: Preferences = serde_json::from_str("{}").unwrap();
    assert_eq!(from_empty.language, "system");
    assert_eq!(from_empty.language_pref(), "system");

    for (input, want) in [
        ("system", "system"),
        ("zh-CN", "zh-CN"),
        ("en", "en"),
        (" zh-cn ", "zh-CN"),
        ("zh", "zh-CN"),
        ("ZH", "zh-CN"),
        ("EN", "en"),
        ("fr", "system"),
        ("", "system"),
        ("neon", "system"),
        ("zh-TW", "system"),
    ] {
        let mut p = Preferences::default();
        p.set_language_choice(input);
        assert_eq!(p.language, want, "input {input:?}");
        assert_eq!(p.language_pref(), want);
        let json = serde_json::to_string(&p).unwrap();
        let back: Preferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back.language, want, "serde roundtrip for {input:?}");
        assert_eq!(back.language_pref(), want);
    }

    for bad in [
        r#"{"language":"fr"}"#,
        r#"{"language":""}"#,
        r#"{"language":"ZH"}"#,
    ] {
        let loaded: Preferences = serde_json::from_str(bad).unwrap();
        let expected = if bad.contains("ZH") {
            "zh-CN"
        } else {
            "system"
        };
        assert_eq!(loaded.language, expected);
    }
    let upper_valid: Preferences = serde_json::from_str(r#"{"language":"EN"}"#).unwrap();
    assert_eq!(upper_valid.language, "en");
}

#[test]
fn prefs_language_store_persistence_and_disk_reload() {
    let dir = std::env::temp_dir().join(format!("fw-w14-p3-lang-store-{}", uuid::Uuid::new_v4()));
    {
        let store = Store::new(&dir);
        let mut prefs = Preferences::default();
        assert_eq!(store.load().language, "system");
        for val in ["zh-CN", "en", "system"] {
            prefs.set_language_choice(val);
            store.save(&prefs).expect("save prefs");
            let loaded = store.load();
            assert_eq!(loaded.language, val);
            assert_eq!(loaded.language_pref(), val);
        }
        prefs.set_language_choice("en");
        store.save(&prefs).unwrap();
        let disk = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(disk.contains("\"language\": \"en\""), "disk json: {disk}");
        // Hand-edited invalid disk value normalizes on load without panicking.
        std::fs::write(
            dir.join("preferences.json"),
            r#"{"language":"not-a-language"}"#,
        )
        .unwrap();
        assert_eq!(store.load().language, "system");
    }
    std::fs::remove_dir_all(&dir).expect("remove temp dir");
}

// ---------------------------------------------------------------------------
// 3-4. Pure language resolution and cache-key decision matrix
// ---------------------------------------------------------------------------

#[test]
fn language_pref_validation_normalization_and_resolve_matrix() {
    for ok in ["system", "zh-CN", "en"] {
        assert!(i18n::is_valid_language_pref(ok));
    }
    for bad in ["ZH", "zh-cn", "zh", "en-US", "", "fr"] {
        assert!(
            !i18n::is_valid_language_pref(bad),
            "{bad:?} must be non-canonical"
        );
    }
    assert!(i18n::is_valid_language_pref(" system "));

    for (input, norm) in [
        ("system", "system"),
        ("zh-CN", "zh-CN"),
        ("zh-cn", "zh-CN"),
        ("ZH", "zh-CN"),
        ("zh", "zh-CN"),
        ("en", "en"),
        ("EN", "en"),
        ("fr", "system"),
        ("", "system"),
        ("zh-TW", "system"),
    ] {
        assert_eq!(
            i18n::normalize_language_pref(input),
            norm,
            "input {input:?}"
        );
    }

    for sys in ["en-US", "ja-JP", "zh-Hans-CN", ""] {
        assert_eq!(i18n::resolve_language("zh-CN", sys), Lang::Zh);
        assert_eq!(i18n::resolve_language("en", sys), Lang::En);
    }
    for sys in ["zh-Hans-CN", "zh-CN", "zh_TW", "zh", "ZH-hans"] {
        assert_eq!(
            i18n::resolve_language("system", sys),
            Lang::Zh,
            "system tag {sys}"
        );
    }
    for sys in ["en-US", "ja-JP", "", "fr-FR"] {
        assert_eq!(
            i18n::resolve_language("system", sys),
            Lang::En,
            "system tag {sys}"
        );
    }
    assert_eq!(i18n::resolve_language("fr", "zh-CN"), Lang::Zh);
    assert_eq!(i18n::resolve_language("fr", "en-US"), Lang::En);
}

#[test]
fn language_key_and_should_apply_ignore_irrelevant_system_locale() {
    assert_eq!(
        i18n::language_key_for("zh-CN", "en-US"),
        i18n::language_key_for("zh-CN", "ja-JP")
    );
    assert_eq!(i18n::language_key_for("zh-CN", "en-US").1, "");
    assert_eq!(
        i18n::language_key_for("zh-cn", "en-US"),
        i18n::language_key_for("zh-CN", "ja-JP")
    );
    assert_ne!(
        i18n::language_key_for("system", "en-US"),
        i18n::language_key_for("system", "ja-JP")
    );
    assert_ne!(
        i18n::language_key_for("zh-CN", "zh-CN"),
        i18n::language_key_for("system", "zh-CN")
    );

    assert_eq!(
        i18n::should_apply_language(None, "system", "zh-CN"),
        Some(Lang::Zh)
    );
    assert_eq!(
        i18n::should_apply_language(None, "system", "en-US"),
        Some(Lang::En)
    );
    assert_eq!(
        i18n::should_apply_language(None, "en", "zh-CN"),
        Some(Lang::En)
    );
    assert_eq!(
        i18n::should_apply_language(Some(("system", "zh-CN")), "system", "zh-CN"),
        None
    );
    assert_eq!(
        i18n::should_apply_language(Some(("system", "zh-CN")), "system", "en-US"),
        Some(Lang::En)
    );
    assert_eq!(
        i18n::should_apply_language(Some(("zh-CN", "")), "zh-CN", "en-US"),
        None
    );
    assert_eq!(
        i18n::should_apply_language(Some(("zh-CN", "")), "en", "en-US"),
        Some(Lang::En)
    );
}

#[test]
fn lang_tag_mapping_edges() {
    assert_eq!(Lang::Zh.tag(), "zh-CN");
    assert_eq!(Lang::En.tag(), "en");
    for z in ["zh", "zh-CN", "zh-Hans-CN", "zh_TW", "ZH-cn"] {
        assert_eq!(Lang::from_tag(z), Lang::Zh, "tag {z}");
        assert_eq!(Lang::resolve_system(z), Lang::Zh);
    }
    for e in ["en", "en-US", "ja-JP", "", "fr-FR"] {
        assert_eq!(Lang::from_tag(e), Lang::En, "tag {e}");
        assert_eq!(Lang::resolve_system(e), Lang::En);
    }
    assert_eq!(Lang::from_en(true), Lang::En);
    assert_eq!(Lang::from_en(false), Lang::Zh);
}

// ---------------------------------------------------------------------------
// 5. sync_language_with caching and non-interference on a ControllerApp
// ---------------------------------------------------------------------------

fn attach_sentinel_file_manager(app: &mut crate::ControllerApp, dir: &std::path::Path) {
    let wire =
        Arc::new(farwing_client_core::features::file_transfer::controller::Transport::default());
    wire.capabilities(true);
    wire.permit(true);
    let fm_dir = dir.join("downloads-sentinel");
    let mgr = crate::file_transfer::FileManager::new(wire, fm_dir, false);
    app.file_manager = Some(mgr);
}

#[test]
fn sync_language_with_caches_key_and_never_touches_session_or_prefs_file() {
    let dir = std::env::temp_dir().join(format!("fw-w14-sync-lang-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    app.session_generation = 42;
    app.connecting = false;
    attach_sentinel_file_manager(&mut app, &dir);

    app.preferences.set_language_choice("system");
    app.save_preferences();
    let prefs_path = dir.join("preferences.json");
    let prefs_before = std::fs::read(&prefs_path).unwrap();
    let fm_local_before = app.file_manager.as_ref().unwrap().snapshot().local_path;

    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);

    app.sync_language_with(&ctx, "zh-CN");
    assert_eq!(
        app.language_apply_count_for_test, 1,
        "first frame applies once"
    );
    for _ in 0..10 {
        app.sync_language_with(&ctx, "zh-CN");
    }
    assert_eq!(
        app.language_apply_count_for_test, 1,
        "same key never re-applies"
    );

    // Explicit zh-CN changes key from ("system", "zh-CN") to ("zh-CN", ""), applies once.
    app.preferences.set_language_choice("zh-CN");
    app.sync_language_with(&ctx, "zh-CN");
    assert_eq!(app.language_apply_count_for_test, 2);
    // Non-system pref ignores later system locale changes entirely.
    for tag in ["en-US", "ja-JP", "fr-FR", ""] {
        app.sync_language_with(&ctx, tag);
    }
    assert_eq!(app.language_apply_count_for_test, 2);
    assert_eq!(i18n::lang(), Lang::Zh);
    assert_eq!(
        farwing_client_core::i18n::language(),
        farwing_client_core::i18n::Language::ZhCn
    );

    assert_eq!(
        app.session_generation, 42,
        "language sync must not bump session gen"
    );
    assert!(app.transport.is_none());
    assert!(!app.connecting);
    assert_eq!(
        app.file_manager.as_ref().unwrap().snapshot().local_path,
        fm_local_before
    );
    assert_eq!(app.preferences.language, "zh-CN");
    let prefs_after = std::fs::read(&prefs_path).unwrap();
    assert_eq!(
        prefs_before, prefs_after,
        "language sync must not rewrite prefs file"
    );

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 6-7. pages.rs save chain + settings Extra language click behavior
// ---------------------------------------------------------------------------

#[test]
fn settings_save_chain_language_triggers_save_but_never_reconnect() {
    let pages = read_src("pages.rs");
    let code = strip_cfg_test_modules(&pages);
    let fn_text = block_from_anchor(&code, "pub(crate) fn settings_screen(");

    assert!(fn_text.contains("next_prefs.set_language_choice(lang_val)"));
    let la_pos = fn_text.find("let anything =").expect("anything binding");
    let la_end = la_pos + fn_text[la_pos..].find(';').unwrap();
    let la_stmt = &fn_text[la_pos..la_end];
    assert!(
        la_stmt.contains("next_prefs.language != self.preferences.language"),
        "anything must include language change: {la_stmt}"
    );

    let anything_block = block_from_anchor(&code, "if anything {");
    let sc_pos = anything_block
        .find("start_connect(")
        .expect("start_connect inside anything block");
    let before_sc = &anything_block[..sc_pos];
    let sc_guard_start = before_sc
        .rfind("if live")
        .expect("live guard before start_connect");
    let sc_guard = &anything_block[sc_guard_start..sc_pos];
    assert!(
        sc_guard.contains("codec_changed || caps_pref_changed"),
        "unexpected start_connect guard: {sc_guard}"
    );
    assert!(
        !sc_guard.contains("language"),
        "language must not trigger start_connect: {sc_guard}"
    );

    let as_pos = anything_block
        .find("apply_stream(")
        .expect("apply_stream inside anything block");
    let before_as = &anything_block[..as_pos];
    let as_guard_start = before_as
        .rfind("if live")
        .expect("live guard before apply_stream");
    let as_guard = &anything_block[as_guard_start..as_pos];
    assert!(
        as_guard.contains("stream_changed || cinema_changed"),
        "unexpected apply_stream guard: {as_guard}"
    );
    assert!(
        !as_guard.contains("language"),
        "language must not trigger apply_stream: {as_guard}"
    );

    let lang_choice_block = block_from_anchor(&code, "if let Some(lang_val) = ex_act.language");
    assert!(!lang_choice_block.contains("i18n::set_lang"));
    assert!(!lang_choice_block.contains("set_lang("));
    assert!(!lang_choice_block.contains("i18n::set"));
    assert!(!anything_block.contains("apply_java_language"));
}

fn collect_label_rects(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<(String, Rect)>) {
    for cs in shapes {
        walk_label_shape(&cs.shape, out);
    }
}

fn walk_label_shape(s: &Shape, out: &mut Vec<(String, Rect)>) {
    match s {
        Shape::Vec(items) => {
            for i in items {
                walk_label_shape(i, out);
            }
        }
        Shape::Text(t) => {
            out.push((
                t.galley.job.text.clone(),
                Rect::from_min_size(t.pos, t.galley.size()),
            ));
        }
        _ => {}
    }
}

fn find_language_option_center(
    shapes: &[egui::epaint::ClippedShape],
    target: &str,
    zh_cn_label: &str,
    system_label: &str,
) -> Pos2 {
    let mut texts = Vec::new();
    collect_label_rects(shapes, &mut texts);
    if target == system_label {
        // Theme group also has a "跟随系统" row higher up. The language one sits
        // immediately above the unique "简体中文" row (one row pitch away).
        let zh_c = texts
            .iter()
            .find(|(t, _)| t == zh_cn_label)
            .map(|(_, r)| r.center())
            .unwrap_or_else(|| panic!("zh_cn anchor label '{zh_cn_label}' missing"));
        let mut best: Option<Pos2> = None;
        let mut best_dist = f32::INFINITY;
        for (t, r) in &texts {
            if t == target {
                let c = r.center();
                let dist = (c.y - zh_c.y).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best = Some(c);
                }
            }
        }
        let c = best.unwrap_or_else(|| panic!("language system row '{target}' missing"));
        assert!(
            best_dist > 0.0 && best_dist < 90.0,
            "language system row too far from 简体中文 row ({best_dist}dp)"
        );
        return c;
    }
    texts
        .iter()
        .find(|(t, _)| t == target)
        .map(|(_, r)| r.center())
        .unwrap_or_else(|| panic!("label '{target}' not found among {} labels", texts.len()))
}

fn click_settings_pos(app: &mut crate::ControllerApp, ctx: &egui::Context, pos: Pos2) {
    let mk = |events: Vec<egui::Event>| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
        events,
        ..Default::default()
    };
    let run = |app: &mut crate::ControllerApp, input| {
        let mut out = ctx.run_ui(input, |ui| app.settings_screen(ui));
        out.textures_delta.clear();
        out
    };
    let _ = run(app, mk(vec![egui::Event::PointerMoved(pos)]));
    for pressed in [true, false] {
        let ev = egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run(app, mk(vec![ev]));
    }
}

#[test]
fn settings_extra_language_rows_48dp_and_click_persist_without_reconnect() {
    // 48dp minimum row height + explicit source sizing check in menu_row.
    assert!(crate::metrics::elastic_row_height(18.0, 48.0, 8.0) >= 48.0);
    assert!(crate::metrics::MIN_TOUCH >= 48.0);
    let controls_settings_src = strip_cfg_test_modules(&read_src("ui/settings.rs"));
    let menu_row_fn = block_from_anchor(&controls_settings_src, "pub fn menu_row(");
    assert!(menu_row_fn.contains("elastic_row_height(content_h, 48.0, pad_y)"));
    assert!(menu_row_fn.contains("allocate_exact_size"));

    let extra_src = strip_cfg_test_modules(&read_src("settings_extra.rs"));
    for tuple_pat in [
        "(\"system\", st.theme_system)",
        "(\"zh-CN\", st.lang_zh_cn)",
        "(\"en\", st.lang_en)",
    ] {
        assert!(
            extra_src.contains(tuple_pat),
            "missing language option {tuple_pat}"
        );
    }

    let dir = std::env::temp_dir().join(format!("fw-w14-settings-lang-{}", uuid::Uuid::new_v4()));
    let mut app = crate::ControllerApp::load(Some(dir.clone()));
    app.screen = crate::Screen::ViewingSettings;
    app.open = Some("dev-w14-lang-test".to_owned());
    app.settings_category = settings::Category::Extra;
    app.settings_subpage = None;
    app.session_generation = 7;
    attach_sentinel_file_manager(&mut app, &dir);
    let fm_before = app.file_manager.as_ref().unwrap().snapshot().local_path;

    let ctx = egui::Context::default();
    fonts::install_fonts(&ctx);
    theme::configure(&ctx);

    let st = crate::i18n::settings::settings_t(Lang::Zh);
    assert_eq!(st.lang_zh_cn, "简体中文");
    assert_eq!(st.lang_en, "English");
    assert_eq!(st.theme_system, "跟随系统");
    assert_eq!(app.preferences.language, "system");

    for (label, expected_id, with_offset_probe) in [
        (st.lang_zh_cn, "zh-CN", true),
        (st.lang_en, "en", false),
        (st.theme_system, "system", false),
    ] {
        // First probe a point 20dp below label center (inside the >=48dp row box,
        // at least 4dp inside its lower half boundary and clear of neighbors).
        if with_offset_probe {
            let shapes = warmup_settings_fixed(&mut app, &ctx);
            let center =
                find_language_option_center(&shapes, label, st.lang_zh_cn, st.theme_system);
            assert!(
                center.y > 0.0 && center.y < 2350.0,
                "{label} off screen {center:?}"
            );
            click_settings_pos(&mut app, &ctx, center + vec2(0.0, 20.0));
            assert_eq!(
                app.preferences.language, expected_id,
                "20dp offset click {label}"
            );
        }
        let shapes = warmup_settings_fixed(&mut app, &ctx);
        let center = find_language_option_center(&shapes, label, st.lang_zh_cn, st.theme_system);
        assert!(center.y > 0.0 && center.y < 2350.0);
        click_settings_pos(&mut app, &ctx, center);

        assert_eq!(
            app.preferences.language, expected_id,
            "center click {label}"
        );
        assert_eq!(app.preferences.language_pref(), expected_id);
        assert_eq!(
            app.session_generation, 7,
            "language click must not reset session"
        );
        assert!(app.transport.is_none());
        assert!(!app.connecting);
        assert_eq!(
            app.file_manager.as_ref().unwrap().snapshot().local_path,
            fm_before
        );
        let disk = std::fs::read_to_string(dir.join("preferences.json")).unwrap();
        assert!(
            disk.contains(&format!("\"language\": \"{expected_id}\"")),
            "disk prefs missing language {expected_id}: {disk}"
        );
        // Saving an English choice in settings must not mutate process-global language.
        assert_eq!(i18n::lang(), Lang::Zh);
    }

    drop(app);
    theme::configure(&ctx);
    let _ = std::fs::remove_dir_all(&dir);
}

fn warmup_settings_fixed(
    app: &mut crate::ControllerApp,
    ctx: &egui::Context,
) -> Vec<egui::epaint::ClippedShape> {
    let mut last = Vec::new();
    for _ in 0..2 {
        let mut o = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420.0, 2400.0))),
                ..Default::default()
            },
            |ui| app.settings_screen(ui),
        );
        o.textures_delta.clear();
        last = o.shapes;
    }
    last
}

// ---------------------------------------------------------------------------
// 8-11. Source scans + behavior for business comparisons and CJK literal zero
// ---------------------------------------------------------------------------

#[test]
fn scanner_helper_handles_fields_mods_fns_raw_strings_and_lifetimes() {
    let snippet = r##"
struct S {
    a: u8,
    #[cfg(test)]
    only_test: usize,
    b: u8,
}
#[cfg(test)]
const T: &str = "测试常量";
#[test]
fn unit_case() { let s = "测试字符串"; let c = '}'; }
#[cfg(test)]
mod tests {
    #[test]
    fn inner() { assert_eq!(1, 1); let x = "内部测试"; }
}
pub fn production<'a>(x: &'a str) -> &'a str {
    let raw = r#"}"#;
    let _ = raw;
    "生产文案保留"
    x
}
"##;
    let out = strip_cfg_test_modules(snippet);
    assert_eq!(out.len(), snippet.len());
    assert!(out.contains("a: u8"));
    assert!(out.contains("b: u8"));
    assert!(!out.contains("only_test"));
    assert!(!out.contains("T: &str"));
    assert!(!out.contains("unit_case"));
    assert!(!out.contains("inner()"));
    assert!(!out.contains("测试"));
    assert!(out.contains("pub fn production<'a>(x: &'a str) -> &'a str"));
    assert!(out.contains("生产文案保留"));
    assert!(out.contains(r##"r#"}"#"##));
    assert!(strip_cfg_test_modules(&out).len() == out.len());
}

#[test]
fn devices_online_offline_comparisons_use_wire_codes_only() {
    for rel in ["ui/controls.rs", "ui/devices.rs"] {
        let raw = read_src(rel);
        let code = strip_cfg_test_modules(&raw);
        assert!(code.len() == raw.len());
        let lits = string_literals_in_code(&code);
        for banned in ["在线", "离线", "上次在线", "上次离线"] {
            assert!(
                !lits.iter().any(|v| v == banned),
                "{rel} non-test code still has status label literal {banned:?}"
            );
        }
        assert!(
            non_test_cjk_literals(&raw).is_empty(),
            "{rel} has non-test CJK literals"
        );
    }

    assert!(controls::is_online("online"));
    assert!(controls::is_online("ONLINE"));
    assert!(!controls::is_online("offline"));
    assert!(!controls::is_online("在线"));
    assert!(!controls::is_online("离线"));

    // Palette-independent comparisons: known codes map to their palette slots;
    // Chinese labels are no longer special-cased and fall into the unknown branch.
    let unknown_color = controls::status_color("unknown-wire-status");
    assert_eq!(controls::status_color("离线"), unknown_color);
    assert_eq!(controls::status_color("在线"), unknown_color);
    assert_eq!(
        controls::status_color("online"),
        controls::status_color("ONLINE")
    );
    assert_eq!(
        controls::status_color("offline"),
        controls::status_color("OFFLINE")
    );
    assert_ne!(
        controls::status_color("online"),
        controls::status_color("offline")
    );
    assert_ne!(controls::status_color("online"), unknown_color);

    use crate::i18n::devices::{devices_t, status_label};
    let zh = devices_t(Lang::Zh);
    assert_eq!(status_label(Lang::Zh, "online", true), "在线");
    assert_eq!(status_label(Lang::Zh, "offline", true), "离线");
    assert_eq!(status_label(Lang::Zh, "online", false), "上次在线");
    assert_eq!(status_label(Lang::Zh, "offline", false), "上次离线");
    assert_eq!(status_label(Lang::Zh, "bogus", true), "状态未知");
    assert_eq!(status_label(Lang::Zh, "在线", true), "状态未知");
    assert_eq!(
        crate::ui::devices::status_label_for(Lang::Zh, "online", true),
        zh.online
    );
    for (st, srv) in [
        ("online", true),
        ("online", false),
        ("offline", true),
        ("offline", false),
    ] {
        let en = status_label(Lang::En, st, srv);
        assert_en_clean(en);
        assert_ne!(en, status_label(Lang::Zh, st, srv));
    }
}

#[test]
fn transfer_state_labels_localized_without_chinese_comparison() {
    use farwing_client_core::features::file_transfer::state::TaskState;

    for rel in ["files_page.rs", "file_transfer.rs"] {
        let raw = read_src(rel);
        let code = strip_cfg_test_modules(&raw);
        let lits = string_literals_in_code(&code);
        for banned in ["失败", "在线", "离线"] {
            assert!(
                !lits.iter().any(|v| v == banned),
                "{rel} non-test code still has literal {banned:?}"
            );
        }
        assert!(
            non_test_cjk_literals(&raw).is_empty(),
            "{rel} non-test CJK literals"
        );
        assert!(!code.contains("state_text =="));
        assert!(!code.contains("== state_text"));
        assert!(!code.contains("state_text !="));
    }

    for (state, up, zh_want) in [
        (TaskState::Failed, true, "失败"),
        (TaskState::Failed, false, "失败"),
        (TaskState::Queued, true, "排队中"),
        (TaskState::Paused, true, "已暂停"),
        (TaskState::Cancelled, false, "已取消"),
        (TaskState::Done, true, "已完成"),
    ] {
        let zh = crate::file_transfer::task_status_label(state, up, Lang::Zh);
        assert_eq!(zh, zh_want, "zh label mismatch: {zh} vs {zh_want}");
        let en = crate::file_transfer::task_status_label(state, up, Lang::En);
        assert_en_clean(en);
        assert_ne!(en, zh);
    }
    let up_run = crate::file_transfer::task_status_label(TaskState::Running, true, Lang::En);
    let down_run = crate::file_transfer::task_status_label(TaskState::Running, false, Lang::En);
    assert_en_clean(up_run);
    assert_en_clean(down_run);
    assert_ne!(
        up_run, down_run,
        "uploading vs downloading differ in English"
    );
}

#[test]
fn viewer_mouse_pad_dispatches_pad_mouse_kind_enum() {
    let raw = read_src("ui/viewer.rs");
    let code = strip_cfg_test_modules(&raw);
    let body = block_from_anchor(&code, "fn draw_mouse_pad(");
    assert!(body.contains("enum PadMouseKind"));
    assert!(body.contains("match kind {"));
    for arm in [
        "PadMouseKind::Left =>",
        "PadMouseKind::Right =>",
        "PadMouseKind::Middle =>",
        "PadMouseKind::Hold =>",
        "PadMouseKind::Collapse =>",
    ] {
        assert!(body.contains(arm), "missing enum dispatch arm {arm}");
    }
    assert!(!body.contains("match label"));
    assert!(!body.contains("_ =>"));
    let lits = string_literals_in_code(body);
    for v in &lits {
        assert!(
            !has_cjk(v),
            "mouse_pad still contains Chinese literal {v:?}"
        );
    }
}

#[test]
fn core_ui_sources_have_zero_non_test_cjk_string_literals() {
    let targets: [(&str, &str); 19] = [
        ("ui/login.rs", "pub fn server_field_id("),
        ("ui/devices.rs", "pub fn set_ui_english("),
        ("ui/controls.rs", "pub fn native_field_slot("),
        ("ui/keys.rs", "fn key("),
        ("ui/gesture.rs", "pub fn label("),
        ("ui/trackpad.rs", "pub fn code("),
        ("ui/viewport.rs", "pub fn label("),
        ("ui/transport.rs", "fn default("),
        ("ui/panels.rs", "pub fn note("),
        ("ui/settings.rs", "pub fn label("),
        ("ui/viewer.rs", "pub fn viewer_audio_badges("),
        ("ui/hud.rs", "fn default("),
        ("files_page.rs", "pub fn files_layout_mode("),
        (
            "session_actions.rs",
            "pub(crate) fn clipboard_blocks_input_pure(",
        ),
        ("pages.rs", "pub(crate) fn sign_in_screen("),
        ("settings_extra.rs", "pub fn from_preferences("),
        ("display_ui.rs", "fn default("),
        ("lib.rs", "pub(crate) fn ui_body("),
        ("file_transfer.rs", "fn backslash("),
    ];
    for (rel, anchor) in targets {
        let raw = read_src(rel);
        let stripped = strip_cfg_test_modules(&raw);
        assert_eq!(stripped.len(), raw.len(), "{rel} length changed");
        assert!(
            stripped.contains(anchor),
            "{rel} lost non-test anchor {anchor}"
        );
        assert!(
            !stripped.contains("#[test]"),
            "{rel} kept #[test] attribute"
        );
        let hits = non_test_cjk_literals(&raw);
        assert!(
            hits.is_empty(),
            "{rel} non-test CJK literals (first 5): {:?}",
            hits.iter().take(5).collect::<Vec<_>>()
        );
    }
}

// ---------------------------------------------------------------------------
// 12-14. EN table fields and new fmt_* ASCII hygiene + ZH verbatim preservation
// ---------------------------------------------------------------------------

#[test]
fn new_92_i18n_en_fields_are_pure_ascii_and_nonempty() {
    let rows: [(&str, &str); 92] = [
        (
            crate::i18n::settings::settings_t(Lang::En).brand_slogan,
            "brand_slogan",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).curve_linear,
            "curve_linear",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).curve_high,
            "curve_high",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).prefer_reduce_fps,
            "prefer_reduce_fps",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).prefer_reduce_bitrate,
            "prefer_reduce_bitrate",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).natural_scroll_short,
            "natural_scroll_short",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).sens_preset_low,
            "sens_preset_low",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).sens_preset_std,
            "sens_preset_std",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).sens_preset_high,
            "sens_preset_high",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mic_up_active,
            "mic_up_active",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mic_starting,
            "mic_starting",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mic_perm_pending,
            "mic_perm_pending",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mic_muted_tap,
            "mic_muted_tap",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).control_resuming,
            "control_resuming",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).status_not_connected,
            "status_not_connected",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).control_denied_short,
            "control_denied_short",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).control_tap_release,
            "control_tap_release",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).watch_tap_request_control,
            "watch_tap_request_control",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).stream_recovering,
            "stream_recovering",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).not_connected_no_control,
            "not_connected_no_control",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).control_request_denied,
            "control_request_denied",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).screen_orientation,
            "screen_orientation",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).lock_landscape,
            "lock_landscape",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).lock_portrait,
            "lock_portrait",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mouse_buttons_title,
            "mouse_buttons_title",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::En).mouse_hold,
            "mouse_hold",
        ),
        (
            crate::i18n::files::t(Lang::En).invalid_or_unwritable_name,
            "invalid_or_unwritable_name",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).dl_continue_min_note,
            "dl_continue_min_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).mic_host_receiving_suffix,
            "mic_host_receiving_suffix",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).mic_cancel_start_wait,
            "mic_cancel_start_wait",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).mic_retry_enable,
            "mic_retry_enable",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).retry_request_again,
            "retry_request_again",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).open_clipboard_card,
            "open_clipboard_card",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).retry_refresh_action,
            "retry_refresh_action",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).retry_save_action,
            "retry_save_action",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).relogin_action,
            "relogin_action",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).request_notification_perm,
            "request_notification_perm",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).view_transfer_action,
            "view_transfer_action",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).bg_transfer_continues,
            "bg_transfer_continues",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).disconnect_session,
            "disconnect_session",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).direct_mode_label,
            "direct_mode_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).segment_password_mode_label,
            "segment_password_mode_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).segment_mode_label,
            "segment_mode_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).clipboard_perm_available,
            "clipboard_perm_available",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).no_clipboard_perm_ascii,
            "no_clipboard_perm_ascii",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).password_mode_short,
            "password_mode_short",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).paste_overwrites_clipboard,
            "paste_overwrites_clipboard",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).this_device_fallback,
            "this_device_fallback",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).codec_host_picks,
            "codec_host_picks",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).codec_h264_note,
            "codec_h264_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).codec_h265_note,
            "codec_h265_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).codec_av1_note,
            "codec_av1_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).codec_auto_note_long,
            "codec_auto_note_long",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).weak_fps_first,
            "weak_fps_first",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).weak_quality_first,
            "weak_quality_first",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).weak_strategy_note_long,
            "weak_strategy_note_long",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).av_sync_label,
            "av_sync_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).cinema_mode_label,
            "cinema_mode_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).cinema_mode_note,
            "cinema_mode_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).background_audio_label,
            "background_audio_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).background_audio_keep,
            "background_audio_keep",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).background_audio_note_long,
            "background_audio_note_long",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).link_copied_fallback_note,
            "link_copied_fallback_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).audio_and_mic_title,
            "audio_and_mic_title",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).screens_and_camera_title,
            "screens_and_camera_title",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).no_active_session,
            "no_active_session",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).display_and_topology_title,
            "display_and_topology_title",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).files_need_session_note,
            "files_need_session_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).trackpad_note_long,
            "trackpad_note_long",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).accel_curve_label,
            "accel_curve_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).accel_linear_note,
            "accel_linear_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).accel_std_note,
            "accel_std_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).accel_fast_note,
            "accel_fast_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).natural_scroll_mac_note,
            "natural_scroll_mac_note",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).trackpad_gesture_tips,
            "trackpad_gesture_tips",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).trackpad_tip_a11y,
            "trackpad_tip_a11y",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).local_keyboard_group,
            "local_keyboard_group",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).secure_kb_compat_label,
            "secure_kb_compat_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).secure_kb_compat_note,
            "secure_kb_compat_note",
        ),
        (
            crate::i18n::settings::display_t(Lang::En).hdr_enabled_suffix,
            "hdr_enabled_suffix",
        ),
        (
            crate::i18n::settings::display_t(Lang::En).hdr_supported_suffix,
            "hdr_supported_suffix",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).connect_no_reply_end,
            "connect_no_reply_end",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).switch_applies_control,
            "switch_applies_control",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).viewer_ended_label,
            "viewer_ended_label",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).clipboard_unwritable_long_copy,
            "clipboard_unwritable_long_copy",
        ),
        (
            crate::i18n::settings::settings_t(Lang::En).retry_copy_label,
            "retry_copy_label",
        ),
        (
            crate::i18n::files::t(Lang::En).dir_not_absolute,
            "dir_not_absolute",
        ),
        (
            crate::i18n::files::t(Lang::En).same_name_exists,
            "same_name_exists",
        ),
        (
            crate::i18n::files::t(Lang::En).scan_cancelled_label,
            "scan_cancelled_label",
        ),
        (
            crate::i18n::files::t(Lang::En).select_specific_file_upload,
            "select_specific_file_upload",
        ),
        (
            crate::i18n::files::t(Lang::En).staging_dir_missing,
            "staging_dir_missing",
        ),
        (
            crate::i18n::files::t(Lang::En).staging_dir_outside_scope,
            "staging_dir_outside_scope",
        ),
    ];
    for (val, name) in rows {
        assert_en_clean(val);
        assert!(!val.is_empty(), "field {name} empty");
    }
}

#[test]
fn new_92_i18n_zh_fields_match_original_literals_verbatim() {
    let rows: [(&str, &str); 92] = [
        (
            crate::i18n::settings::settings_t(Lang::Zh).brand_slogan,
            "心向彼方，振翅翱翔",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).curve_linear,
            "线性",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).curve_high,
            "高速",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).prefer_reduce_fps,
            "优先降低帧率",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).prefer_reduce_bitrate,
            "优先降低码率",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).natural_scroll_short,
            "自然滚动",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).sens_preset_low,
            "灵敏度 0.8×",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).sens_preset_std,
            "灵敏度 1.0×",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).sens_preset_high,
            "灵敏度 1.5×",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).mic_up_active,
            "麦克风上行中·点按关",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).mic_starting,
            "麦克风开启中…",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).mic_perm_pending,
            "麦克风待授权·取消",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).mic_muted_tap,
            "已静音·点按取消",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).control_resuming,
            "恢复中…",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).status_not_connected,
            "未连接",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).control_denied_short,
            "被拒",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).control_tap_release,
            "控制中 · 点击交还",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).watch_tap_request_control,
            "仅观看 · 申请控制",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).stream_recovering,
            "传输恢复中…",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).not_connected_no_control,
            "未连接 · 控制不可用",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).control_request_denied,
            "控制权被拒",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).screen_orientation,
            "屏幕方向",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).lock_landscape,
            "锁定横屏",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).lock_portrait,
            "锁定竖屏",
        ),
        (
            crate::i18n::viewer::viewer_t(Lang::Zh).mouse_buttons_title,
            "鼠标键",
        ),
        (crate::i18n::viewer::viewer_t(Lang::Zh).mouse_hold, "按住"),
        (
            crate::i18n::files::t(Lang::Zh).invalid_or_unwritable_name,
            "名称无效或当前目录不可写入",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).dl_continue_min_note,
            "最小化后下载继续且不阻断远端触控；关闭卡片会清理未下载的文件列表",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).mic_host_receiving_suffix,
            " · 被控端正在接收",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).mic_cancel_start_wait,
            "取消麦克风开启等待",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).mic_retry_enable,
            "重试开启",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).retry_request_again,
            "重新申请",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).open_clipboard_card,
            "打开剪贴板卡片",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).retry_refresh_action,
            "重试刷新",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).retry_save_action,
            "重试保存",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).relogin_action,
            "重新登录",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).request_notification_perm,
            "申请通知权限",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).view_transfer_action,
            "查看传输",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).bg_transfer_continues,
            "后台传输/会话仍在继续",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).disconnect_session,
            "断开会话",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).direct_mode_label,
            "直输模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).segment_password_mode_label,
            "整段 · 密码模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).segment_mode_label,
            "整段模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).clipboard_perm_available,
            "剪贴板权限可用",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).no_clipboard_perm_ascii,
            "无剪贴板权限：ASCII 走按键",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).password_mode_short,
            "密码模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).paste_overwrites_clipboard,
            "粘贴将覆盖远端剪贴板",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).this_device_fallback,
            "这台设备",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).codec_host_picks,
            "被控端自选",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).codec_h264_note,
            "兼容优先",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).codec_h265_note,
            "码率更低",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).codec_av1_note,
            "高效压缩",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).codec_auto_note_long,
            "默认「自动」由被控端在双方都能解码的格式里挑选；指定编码会在重连后优先协商该格式。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).weak_fps_first,
            "帧率优先",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).weak_quality_first,
            "画质优先",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).weak_strategy_note_long,
            "网络变差时：优先降低码率能保住流畅帧率，画面细节会波动；优先降低帧率能保住清晰度，动作流畅度会下降。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).av_sync_label,
            "音画同步",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).cinema_mode_label,
            "影院模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).cinema_mode_note,
            "音画同步平滑优先，端到端延迟略高；实时作用于当前播放",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).background_audio_label,
            "后台声音",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).background_audio_keep,
            "后台继续播放声音",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).background_audio_note_long,
            "关闭时切到后台自动暂停远端声音并释放音频焦点，回前台恢复；开启时后台继续播放",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).link_copied_fallback_note,
            "系统剪贴板暂不可写，已在弹窗中提供完整链接供选择复制。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).audio_and_mic_title,
            "声音与麦克风",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).screens_and_camera_title,
            "屏幕与摄像头",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).no_active_session,
            "当前未连接会话。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).display_and_topology_title,
            "显示与拓扑",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).files_need_session_note,
            "当前未连接会话，请先在设备页进入文件传输。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).trackpad_note_long,
            "软件触控板模式的指针手感与双指滚动方向；直接触控不受影响",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).accel_curve_label,
            "加速曲线",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).accel_linear_note,
            "指针移动速度与手指滑动严格成比例",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).accel_std_note,
            "慢滑精确、快滑略有加速（默认）",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).accel_fast_note,
            "大幅跨屏滑动更省力，最高 2× 加速",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).natural_scroll_mac_note,
            "关闭（默认 Windows）：手指上滑时屏幕内容向下移动；开启：内容朝手指方向移动（手指上滑、内容向上移）",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).trackpad_gesture_tips,
            "双指轻点右键立即触发；三指轻点开/关远端键盘；锁定的修饰键会包在画面点击上；2.5× 缩放请用「操作 → 画面缩放」按钮。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).trackpad_tip_a11y,
            "触控板提示",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).local_keyboard_group,
            "本地键盘",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).secure_kb_compat_label,
            "安全键盘兼容模式",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).secure_kb_compat_note,
            "部分国产系统的密码安全键盘会劫持输入框：开启后改用普通文本类型接收密码（无 0x90 变体），本地掩码、禁联想与禁剪切复制保持不变",
        ),
        (
            crate::i18n::settings::display_t(Lang::Zh).hdr_enabled_suffix,
            " · HDR 开启",
        ),
        (
            crate::i18n::settings::display_t(Lang::Zh).hdr_supported_suffix,
            " · 支持 HDR",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).connect_no_reply_end,
            "连接在收到被控端应答前结束",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).switch_applies_control,
            "切换后的会话将申请远程控制权。",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).viewer_ended_label,
            "画面已结束",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).clipboard_unwritable_long_copy,
            "系统剪贴板暂不可写。请长按下方完整链接进行选择复制：",
        ),
        (
            crate::i18n::settings::settings_t(Lang::Zh).retry_copy_label,
            "重试复制",
        ),
        (
            crate::i18n::files::t(Lang::Zh).dir_not_absolute,
            "目录不是绝对路径",
        ),
        (
            crate::i18n::files::t(Lang::Zh).same_name_exists,
            "同名文件已存在",
        ),
        (
            crate::i18n::files::t(Lang::Zh).scan_cancelled_label,
            "扫描已取消",
        ),
        (
            crate::i18n::files::t(Lang::Zh).select_specific_file_upload,
            "请选择具体文件上传",
        ),
        (
            crate::i18n::files::t(Lang::Zh).staging_dir_missing,
            "暂存批次目录不存在或不可读",
        ),
        (
            crate::i18n::files::t(Lang::Zh).staging_dir_outside_scope,
            "暂存批次目录不在允许的暂存范围内",
        ),
    ];
    for (val, want) in rows {
        assert_eq!(val, want, "ZH field mismatch for {want}");
        assert!(!val.is_empty());
    }
}

#[test]
fn new_23_i18n_en_fmt_functions_ascii_and_contain_params() {
    let en_fmt_cached_device_count = crate::i18n::devices::fmt_cached_device_count(Lang::En, 7100);
    assert_en_clean(&en_fmt_cached_device_count);
    assert!(
        en_fmt_cached_device_count.contains("7100"),
        "{} missing param 7100",
        en_fmt_cached_device_count
    );
    let en_fmt_transferring_badge = crate::i18n::viewer::fmt_transferring_badge(Lang::En, 7100);
    assert_en_clean(&en_fmt_transferring_badge);
    assert!(
        en_fmt_transferring_badge.contains("7100"),
        "{} missing param 7100",
        en_fmt_transferring_badge
    );
    let en_fmt_reset_zoom_ratio = crate::i18n::viewer::fmt_reset_zoom_ratio(Lang::En, 1.5_f64);
    assert_en_clean(&en_fmt_reset_zoom_ratio);
    assert!(
        en_fmt_reset_zoom_ratio.contains("1.5"),
        "{} missing param 1.5",
        en_fmt_reset_zoom_ratio
    );
    let en_fmt_downloading_pct = crate::i18n::viewer::fmt_downloading_pct(Lang::En, 7100);
    assert_en_clean(&en_fmt_downloading_pct);
    assert!(
        en_fmt_downloading_pct.contains("7100"),
        "{} missing param 7100",
        en_fmt_downloading_pct
    );
    let en_fmt_clipboard_files_summary =
        crate::i18n::viewer::fmt_clipboard_files_summary(Lang::En, 7100, 1.5_f64);
    assert_en_clean(&en_fmt_clipboard_files_summary);
    assert!(
        en_fmt_clipboard_files_summary.contains("7100"),
        "{} missing param 7100",
        en_fmt_clipboard_files_summary
    );
    assert!(
        en_fmt_clipboard_files_summary.contains("1.5"),
        "{} missing param 1.5",
        en_fmt_clipboard_files_summary
    );
    let en_fmt_mic_status_line =
        crate::i18n::viewer::fmt_mic_status_line(Lang::En, 7100, 7111, 7122);
    assert_en_clean(&en_fmt_mic_status_line);
    assert!(
        en_fmt_mic_status_line.contains("7100"),
        "{} missing param 7100",
        en_fmt_mic_status_line
    );
    assert!(
        en_fmt_mic_status_line.contains("7111"),
        "{} missing param 7111",
        en_fmt_mic_status_line
    );
    assert!(
        en_fmt_mic_status_line.contains("7122"),
        "{} missing param 7122",
        en_fmt_mic_status_line
    );
    let en_fmt_mic_status_error = crate::i18n::viewer::fmt_mic_status_error(Lang::En, 7100);
    assert_en_clean(&en_fmt_mic_status_error);
    assert!(
        en_fmt_mic_status_error.contains("7100"),
        "{} missing param 7100",
        en_fmt_mic_status_error
    );
    let en_fmt_limit_short = crate::i18n::settings::fmt_limit_short(Lang::En, 7100);
    assert_en_clean(&en_fmt_limit_short);
    assert!(
        en_fmt_limit_short.contains("7100"),
        "{} missing param 7100",
        en_fmt_limit_short
    );
    let en_fmt_sensitivity_ratio = crate::i18n::settings::fmt_sensitivity_ratio(Lang::En, 1.5_f64);
    assert_en_clean(&en_fmt_sensitivity_ratio);
    assert!(
        en_fmt_sensitivity_ratio.contains("1.5"),
        "{} missing param 1.5",
        en_fmt_sensitivity_ratio
    );
    let en_fmt_screen_current_mode_dpi =
        crate::i18n::settings::fmt_screen_current_mode_dpi(Lang::En, 7100, 7111, 7122, 7133);
    assert_en_clean(&en_fmt_screen_current_mode_dpi);
    assert!(
        en_fmt_screen_current_mode_dpi.contains("7100"),
        "{} missing param 7100",
        en_fmt_screen_current_mode_dpi
    );
    assert!(
        en_fmt_screen_current_mode_dpi.contains("7111"),
        "{} missing param 7111",
        en_fmt_screen_current_mode_dpi
    );
    assert!(
        en_fmt_screen_current_mode_dpi.contains("7122"),
        "{} missing param 7122",
        en_fmt_screen_current_mode_dpi
    );
    assert!(
        en_fmt_screen_current_mode_dpi.contains("7133"),
        "{} missing param 7133",
        en_fmt_screen_current_mode_dpi
    );
    let en_fmt_recommended_suffix = crate::i18n::settings::fmt_recommended_suffix(Lang::En, 7100);
    assert_en_clean(&en_fmt_recommended_suffix);
    assert!(
        en_fmt_recommended_suffix.contains("7100"),
        "{} missing param 7100",
        en_fmt_recommended_suffix
    );
    let en_fmt_link_unusable = crate::i18n::settings::fmt_link_unusable(Lang::En, 7100);
    assert_en_clean(&en_fmt_link_unusable);
    assert!(
        en_fmt_link_unusable.contains("7100"),
        "{} missing param 7100",
        en_fmt_link_unusable
    );
    let en_fmt_cleanup_temp_failed_detail =
        crate::i18n::files::fmt_cleanup_temp_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_cleanup_temp_failed_detail);
    assert!(
        en_fmt_cleanup_temp_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_cleanup_temp_failed_detail
    );
    let en_fmt_read_local_dir_failed_detail =
        crate::i18n::files::fmt_read_local_dir_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_read_local_dir_failed_detail);
    assert!(
        en_fmt_read_local_dir_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_read_local_dir_failed_detail
    );
    let en_fmt_open_local_dir_failed_detail =
        crate::i18n::files::fmt_open_local_dir_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_open_local_dir_failed_detail);
    assert!(
        en_fmt_open_local_dir_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_open_local_dir_failed_detail
    );
    let en_fmt_staging_file_missing = crate::i18n::files::fmt_staging_file_missing(Lang::En, 7100);
    assert_en_clean(&en_fmt_staging_file_missing);
    assert!(
        en_fmt_staging_file_missing.contains("7100"),
        "{} missing param 7100",
        en_fmt_staging_file_missing
    );
    let en_fmt_staging_not_regular_file =
        crate::i18n::files::fmt_staging_not_regular_file(Lang::En, 7100);
    assert_en_clean(&en_fmt_staging_not_regular_file);
    assert!(
        en_fmt_staging_not_regular_file.contains("7100"),
        "{} missing param 7100",
        en_fmt_staging_not_regular_file
    );
    let en_fmt_staging_outside_batch =
        crate::i18n::files::fmt_staging_outside_batch(Lang::En, 7100);
    assert_en_clean(&en_fmt_staging_outside_batch);
    assert!(
        en_fmt_staging_outside_batch.contains("7100"),
        "{} missing param 7100",
        en_fmt_staging_outside_batch
    );
    let en_fmt_staging_enqueue_failed =
        crate::i18n::files::fmt_staging_enqueue_failed(Lang::En, 7100);
    assert_en_clean(&en_fmt_staging_enqueue_failed);
    assert!(
        en_fmt_staging_enqueue_failed.contains("7100"),
        "{} missing param 7100",
        en_fmt_staging_enqueue_failed
    );
    let en_fmt_mkdir_failed_detail = crate::i18n::files::fmt_mkdir_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_mkdir_failed_detail);
    assert!(
        en_fmt_mkdir_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_mkdir_failed_detail
    );
    let en_fmt_partial_delete_failed_detail =
        crate::i18n::files::fmt_partial_delete_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_partial_delete_failed_detail);
    assert!(
        en_fmt_partial_delete_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_partial_delete_failed_detail
    );
    let en_fmt_rename_failed_detail = crate::i18n::files::fmt_rename_failed_detail(Lang::En, 7100);
    assert_en_clean(&en_fmt_rename_failed_detail);
    assert!(
        en_fmt_rename_failed_detail.contains("7100"),
        "{} missing param 7100",
        en_fmt_rename_failed_detail
    );
    let en_fmt_exported_to_downloads =
        crate::i18n::files::fmt_exported_to_downloads(Lang::En, 7100);
    assert_en_clean(&en_fmt_exported_to_downloads);
    assert!(
        en_fmt_exported_to_downloads.contains("7100"),
        "{} missing param 7100",
        en_fmt_exported_to_downloads
    );

    let zh_fmt_cached_device_count = crate::i18n::devices::fmt_cached_device_count(Lang::Zh, 7100);
    assert!(!zh_fmt_cached_device_count.is_empty());
    assert!(
        zh_fmt_cached_device_count.contains("7100"),
        "{} missing param 7100",
        zh_fmt_cached_device_count
    );
    let zh_fmt_transferring_badge = crate::i18n::viewer::fmt_transferring_badge(Lang::Zh, 7100);
    assert!(!zh_fmt_transferring_badge.is_empty());
    assert!(
        zh_fmt_transferring_badge.contains("7100"),
        "{} missing param 7100",
        zh_fmt_transferring_badge
    );
    let zh_fmt_reset_zoom_ratio = crate::i18n::viewer::fmt_reset_zoom_ratio(Lang::Zh, 1.5_f64);
    assert!(!zh_fmt_reset_zoom_ratio.is_empty());
    assert!(
        zh_fmt_reset_zoom_ratio.contains("1.5"),
        "{} missing param 1.5",
        zh_fmt_reset_zoom_ratio
    );
    let zh_fmt_downloading_pct = crate::i18n::viewer::fmt_downloading_pct(Lang::Zh, 7100);
    assert!(!zh_fmt_downloading_pct.is_empty());
    assert!(
        zh_fmt_downloading_pct.contains("7100"),
        "{} missing param 7100",
        zh_fmt_downloading_pct
    );
    let zh_fmt_clipboard_files_summary =
        crate::i18n::viewer::fmt_clipboard_files_summary(Lang::Zh, 7100, 1.5_f64);
    assert!(!zh_fmt_clipboard_files_summary.is_empty());
    assert!(
        zh_fmt_clipboard_files_summary.contains("7100"),
        "{} missing param 7100",
        zh_fmt_clipboard_files_summary
    );
    assert!(
        zh_fmt_clipboard_files_summary.contains("1.5"),
        "{} missing param 1.5",
        zh_fmt_clipboard_files_summary
    );
    let zh_fmt_mic_status_line =
        crate::i18n::viewer::fmt_mic_status_line(Lang::Zh, 7100, 7111, 7122);
    assert!(!zh_fmt_mic_status_line.is_empty());
    assert!(
        zh_fmt_mic_status_line.contains("7100"),
        "{} missing param 7100",
        zh_fmt_mic_status_line
    );
    assert!(
        zh_fmt_mic_status_line.contains("7111"),
        "{} missing param 7111",
        zh_fmt_mic_status_line
    );
    assert!(
        zh_fmt_mic_status_line.contains("7122"),
        "{} missing param 7122",
        zh_fmt_mic_status_line
    );
    let zh_fmt_mic_status_error = crate::i18n::viewer::fmt_mic_status_error(Lang::Zh, 7100);
    assert!(!zh_fmt_mic_status_error.is_empty());
    assert!(
        zh_fmt_mic_status_error.contains("7100"),
        "{} missing param 7100",
        zh_fmt_mic_status_error
    );
    let zh_fmt_limit_short = crate::i18n::settings::fmt_limit_short(Lang::Zh, 7100);
    assert!(!zh_fmt_limit_short.is_empty());
    assert!(
        zh_fmt_limit_short.contains("7100"),
        "{} missing param 7100",
        zh_fmt_limit_short
    );
    let zh_fmt_sensitivity_ratio = crate::i18n::settings::fmt_sensitivity_ratio(Lang::Zh, 1.5_f64);
    assert!(!zh_fmt_sensitivity_ratio.is_empty());
    assert!(
        zh_fmt_sensitivity_ratio.contains("1.5"),
        "{} missing param 1.5",
        zh_fmt_sensitivity_ratio
    );
    let zh_fmt_screen_current_mode_dpi =
        crate::i18n::settings::fmt_screen_current_mode_dpi(Lang::Zh, 7100, 7111, 7122, 7133);
    assert!(!zh_fmt_screen_current_mode_dpi.is_empty());
    assert!(
        zh_fmt_screen_current_mode_dpi.contains("7100"),
        "{} missing param 7100",
        zh_fmt_screen_current_mode_dpi
    );
    assert!(
        zh_fmt_screen_current_mode_dpi.contains("7111"),
        "{} missing param 7111",
        zh_fmt_screen_current_mode_dpi
    );
    assert!(
        zh_fmt_screen_current_mode_dpi.contains("7122"),
        "{} missing param 7122",
        zh_fmt_screen_current_mode_dpi
    );
    assert!(
        zh_fmt_screen_current_mode_dpi.contains("7133"),
        "{} missing param 7133",
        zh_fmt_screen_current_mode_dpi
    );
    let zh_fmt_recommended_suffix = crate::i18n::settings::fmt_recommended_suffix(Lang::Zh, 7100);
    assert!(!zh_fmt_recommended_suffix.is_empty());
    assert!(
        zh_fmt_recommended_suffix.contains("7100"),
        "{} missing param 7100",
        zh_fmt_recommended_suffix
    );
    let zh_fmt_link_unusable = crate::i18n::settings::fmt_link_unusable(Lang::Zh, 7100);
    assert!(!zh_fmt_link_unusable.is_empty());
    assert!(
        zh_fmt_link_unusable.contains("7100"),
        "{} missing param 7100",
        zh_fmt_link_unusable
    );
    let zh_fmt_cleanup_temp_failed_detail =
        crate::i18n::files::fmt_cleanup_temp_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_cleanup_temp_failed_detail.is_empty());
    assert!(
        zh_fmt_cleanup_temp_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_cleanup_temp_failed_detail
    );
    let zh_fmt_read_local_dir_failed_detail =
        crate::i18n::files::fmt_read_local_dir_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_read_local_dir_failed_detail.is_empty());
    assert!(
        zh_fmt_read_local_dir_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_read_local_dir_failed_detail
    );
    let zh_fmt_open_local_dir_failed_detail =
        crate::i18n::files::fmt_open_local_dir_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_open_local_dir_failed_detail.is_empty());
    assert!(
        zh_fmt_open_local_dir_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_open_local_dir_failed_detail
    );
    let zh_fmt_staging_file_missing = crate::i18n::files::fmt_staging_file_missing(Lang::Zh, 7100);
    assert!(!zh_fmt_staging_file_missing.is_empty());
    assert!(
        zh_fmt_staging_file_missing.contains("7100"),
        "{} missing param 7100",
        zh_fmt_staging_file_missing
    );
    let zh_fmt_staging_not_regular_file =
        crate::i18n::files::fmt_staging_not_regular_file(Lang::Zh, 7100);
    assert!(!zh_fmt_staging_not_regular_file.is_empty());
    assert!(
        zh_fmt_staging_not_regular_file.contains("7100"),
        "{} missing param 7100",
        zh_fmt_staging_not_regular_file
    );
    let zh_fmt_staging_outside_batch =
        crate::i18n::files::fmt_staging_outside_batch(Lang::Zh, 7100);
    assert!(!zh_fmt_staging_outside_batch.is_empty());
    assert!(
        zh_fmt_staging_outside_batch.contains("7100"),
        "{} missing param 7100",
        zh_fmt_staging_outside_batch
    );
    let zh_fmt_staging_enqueue_failed =
        crate::i18n::files::fmt_staging_enqueue_failed(Lang::Zh, 7100);
    assert!(!zh_fmt_staging_enqueue_failed.is_empty());
    assert!(
        zh_fmt_staging_enqueue_failed.contains("7100"),
        "{} missing param 7100",
        zh_fmt_staging_enqueue_failed
    );
    let zh_fmt_mkdir_failed_detail = crate::i18n::files::fmt_mkdir_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_mkdir_failed_detail.is_empty());
    assert!(
        zh_fmt_mkdir_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_mkdir_failed_detail
    );
    let zh_fmt_partial_delete_failed_detail =
        crate::i18n::files::fmt_partial_delete_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_partial_delete_failed_detail.is_empty());
    assert!(
        zh_fmt_partial_delete_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_partial_delete_failed_detail
    );
    let zh_fmt_rename_failed_detail = crate::i18n::files::fmt_rename_failed_detail(Lang::Zh, 7100);
    assert!(!zh_fmt_rename_failed_detail.is_empty());
    assert!(
        zh_fmt_rename_failed_detail.contains("7100"),
        "{} missing param 7100",
        zh_fmt_rename_failed_detail
    );
    let zh_fmt_exported_to_downloads =
        crate::i18n::files::fmt_exported_to_downloads(Lang::Zh, 7100);
    assert!(!zh_fmt_exported_to_downloads.is_empty());
    assert!(
        zh_fmt_exported_to_downloads.contains("7100"),
        "{} missing param 7100",
        zh_fmt_exported_to_downloads
    );
}

// ---------------------------------------------------------------------------
// 15-16. Java UiStrings language switch chain and DEX class loader sharing
// ---------------------------------------------------------------------------

#[test]
fn editor_java_language_switch_order_shared_loader_and_editor_start() {
    let raw = read_src("editor.rs");
    let code = strip_cfg_test_modules(&raw);
    assert!(code.contains("fn apply_lang_tag_on_env("));
    let body = block_from_anchor(&code, "fn apply_lang_tag_on_env(");

    let set_pos = body
        .find("jni_str!(\"setLanguageTag\")")
        .expect("setLanguageTag call");
    let refresh_pos = body
        .find("jni_str!(\"refreshOpenDialogs\")")
        .expect("refreshOpenDialogs call");
    assert!(
        set_pos < refresh_pos,
        "setLanguageTag must run before refreshOpenDialogs"
    );

    let remote_pos = body.find("remote.as_obj()").expect("remote.as_obj()");
    let gc_pos = body
        .find("jni_str!(\"getClassLoader\")")
        .expect("getClassLoader call");
    let lc_pos = body
        .find("jni_str!(\"loadClass\")")
        .expect("loadClass call");
    assert!(
        gc_pos > remote_pos && gc_pos - remote_pos < 80,
        "loader from remote class object"
    );
    assert!(lc_pos > gc_pos, "loadClass after getClassLoader");
    assert_eq!(
        body.matches("jni_str!(\"getClassLoader\")").count(),
        1,
        "exactly one getClassLoader in apply_lang_tag_on_env (on remote, not activity)"
    );
    let loader_ref = body[..lc_pos]
        .rfind("&loader")
        .expect("&loader receiver before loadClass");
    assert!(
        lc_pos - loader_ref < 60,
        "&loader must be loadClass receiver"
    );
    assert!(!body.contains("activity.getClassLoader"));
    assert!(body.contains("UI_STRINGS_CLASS"));

    let start_body = block_from_anchor(&code, "fn start(native: Native");
    assert!(start_body.contains("ensure_remote_class(env, &activity)"));
    assert!(start_body.contains("PENDING_LANG_TAG"));
    assert!(start_body.contains("apply_lang_tag_on_env(env, &activity, &tag)"));

    let refresh_now = block_from_anchor(&code, "pub fn refresh_status_now(&self, text: &str)");
    assert!(refresh_now.contains("jni_str!(\"updateStatus\")"));

    // apply_java_language non-Android stub returns true without touching global state;
    // sync_language_with and lib.rs must call it and keep last_language_key consistent.
    let lib_code = strip_cfg_test_modules(&read_src("lib.rs"));
    let sync_fn = block_from_anchor(&lib_code, "pub(crate) fn sync_language_with(");
    assert!(sync_fn.contains("crate::i18n::set_lang(lang)"));
    assert!(sync_fn.contains("farwing_client_core::i18n::set(core_lang)"));
    assert!(sync_fn.contains("editor::apply_java_language(self.native.vm, lang.tag())"));
    assert!(sync_fn.contains("self.last_language_key = Some(key)"));
    assert!(sync_fn.contains("ed.refresh_status_now(&text)"));

    let ui_body_fn = block_from_anchor(&lib_code, "pub(crate) fn ui_body(");
    let app_idx = ui_body_fn.find("self.sync_appearance(&ctx);").unwrap();
    let lang_idx = ui_body_fn.find("self.sync_language(&ctx);").unwrap();
    assert!(
        app_idx < lang_idx,
        "sync_language called right after sync_appearance in ui_body"
    );
}

#[test]
fn java_ui_strings_and_remote_editor_declare_language_methods() {
    let ui_java = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/java/UiStrings.java"));
    let remote_java = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/java/RemoteEditor.java"
    ));

    assert!(ui_java.contains("public static void setLanguageTag(String tag)"));
    assert!(ui_java.contains("private static volatile String overrideTag;"));
    assert!(ui_java.contains("public static String languageTag()"));
    assert!(remote_java.contains("public static void refreshOpenDialogs()"));
    assert!(remote_java.contains("public void refreshStrings()"));
    assert!(remote_java.matches("UiStrings").count() >= 5);
}
