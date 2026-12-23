#![allow(dead_code)]
// Pure-std SAF staging, result parsing, and upload planning core.
//
// BridgeActivity JSON contract (UTF-8, one object per result):
// {
//   "requestId": "<non-empty string>",
//   "status": "ok" | "partial" | "error" | "cancelled" | "aborted",
//   "errorCode": "" | "no_picker" | "staging_failed" | "no_space" | "uri_unreadable"
//                | "io_failed" | "invalid_uri" | "cancelled" | "user_back" | ...,
//   "skipped": <non-negative int, count truncated above MAX_SELECTION_FILES ONLY>,
//   "failed": <non-negative int, count of per-item copy failures>,
//   "files": [ { "path": "<abs path>", "name": "<safe name>", "size": <u64 bytes> } ]
// }
// `skipped` never includes per-item failures; `failed` carries those.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const STAGING_DIR_NAME: &str = ".saf-staging";
pub const MAX_SELECTION_FILES: usize = 200;
pub const MIN_FREE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_NAME_UTF8_BYTES: usize = 180;
pub const STALE_STAGING_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;

const MAX_JSON_DEPTH: usize = 64;

pub fn staging_root(local_root: &Path) -> PathBuf {
    local_root.join(STAGING_DIR_NAME)
}

fn is_forbidden_name_char(c: char) -> bool {
    matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
}

fn utf8_char_len(c: char) -> usize {
    let u = c as u32;
    if u < 0x80 {
        1
    } else if u < 0x800 {
        2
    } else if u < 0x10000 {
        3
    } else {
        4
    }
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for c in s.chars() {
        let w = utf8_char_len(c);
        if used + w > max_bytes {
            break;
        }
        out.push(c);
        used += w;
    }
    out
}

pub fn sanitize_name(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for c in raw.chars() {
        if is_forbidden_name_char(c) {
            cleaned.push('_');
        } else {
            cleaned.push(c);
        }
    }
    while cleaned.ends_with(' ') || cleaned.ends_with('.') {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        cleaned = String::from("document");
    }
    if cleaned.len() <= MAX_NAME_UTF8_BYTES {
        return cleaned;
    }
    let mut stem = cleaned.as_str();
    let mut ext = "";
    if let Some(dot) = cleaned.rfind('.') {
        if dot > 0 {
            let cand_ext = &cleaned[dot..];
            if cand_ext.len() <= 20 {
                stem = &cleaned[..dot];
                ext = cand_ext;
            }
        }
    }
    let ext_len = ext.len();
    let stem_budget = MAX_NAME_UTF8_BYTES.saturating_sub(ext_len);
    let mut out = format!("{}{}", truncate_utf8(stem, stem_budget), ext);
    if out.len() > MAX_NAME_UTF8_BYTES {
        out = truncate_utf8(&out, MAX_NAME_UTF8_BYTES);
    }
    if out.is_empty() {
        out = String::from("document");
    }
    out
}

pub fn is_local_listing_entry(name: &str) -> bool {
    name != STAGING_DIR_NAME
}

fn is_symlink_path(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(true)
}

pub fn is_safe_batch_cleanup_dir(local_root: &Path, candidate: &Path) -> bool {
    if is_symlink_path(candidate) {
        return false;
    }
    let Ok(local_canon) = std::fs::canonicalize(local_root) else {
        return false;
    };
    let Ok(staging_canon) = std::fs::canonicalize(staging_root(&local_canon)) else {
        return false;
    };
    let Ok(cand_canon) = std::fs::canonicalize(candidate) else {
        return false;
    };
    cand_canon.starts_with(&staging_canon)
        && cand_canon != staging_canon
        && cand_canon.parent() == Some(staging_canon.as_path())
        && cand_canon.is_dir()
}

pub fn is_safe_staged_file(local_root: &Path, file: &Path) -> bool {
    if is_symlink_path(file) {
        return false;
    }
    let Ok(local_canon) = std::fs::canonicalize(local_root) else {
        return false;
    };
    let Ok(staging_canon) = std::fs::canonicalize(staging_root(&local_canon)) else {
        return false;
    };
    let Ok(file_canon) = std::fs::canonicalize(file) else {
        return false;
    };
    file_canon.starts_with(&staging_canon) && file_canon != staging_canon && file_canon.is_file()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerStatus {
    Ok,
    Partial,
    Cancelled,
    Error,
    Aborted,
    Unknown,
}

impl PickerStatus {
    pub fn from_str(s: &str) -> Self {
        match s {
            "ok" => Self::Ok,
            "partial" => Self::Partial,
            "cancelled" => Self::Cancelled,
            "error" => Self::Error,
            "aborted" => Self::Aborted,
            _ => Self::Unknown,
        }
    }

    pub fn parse(s: &str) -> Self {
        Self::from_str(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerBatchResult {
    pub request_id: String,
    pub status: PickerStatus,
    pub error_code: String,
    pub skipped: u64,
    pub failed: u64,
    pub files: Vec<StagedFile>,
}

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

struct JsonParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, b: u8) -> Result<(), String> {
        if self.peek() == Some(b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected '{}' at byte {}", b as char, self.pos))
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err("truncated \\u escape".to_string());
        }
        let mut v: u32 = 0;
        for _ in 0..4 {
            let b = self.bytes[self.pos];
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u32,
                b'a'..=b'f' => (b - b'a' + 10) as u32,
                b'A'..=b'F' => (b - b'A' + 10) as u32,
                _ => return Err("invalid hex digit in \\u escape".to_string()),
            };
            v = (v << 4) | d;
            self.pos += 1;
        }
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        let mut seg_start = self.pos;
        loop {
            let Some(b) = self.peek() else {
                return Err("unterminated string".to_string());
            };
            match b {
                b'"' => {
                    out.push_str(&self.src[seg_start..self.pos]);
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.src[seg_start..self.pos]);
                    self.pos += 1;
                    let Some(esc) = self.peek() else {
                        return Err("unterminated escape".to_string());
                    };
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let u1 = self.parse_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&u1) {
                                if self.peek() != Some(b'\\')
                                    || self.bytes.get(self.pos + 1).copied() != Some(b'u')
                                {
                                    return Err("high surrogate without low surrogate".to_string());
                                }
                                self.pos += 2;
                                let u2 = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&u2) {
                                    return Err("invalid low surrogate".to_string());
                                }
                                0x10000 + ((u1 - 0xD800) << 10) + (u2 - 0xDC00)
                            } else if (0xDC00..=0xDFFF).contains(&u1) {
                                return Err("lone low surrogate".to_string());
                            } else {
                                u1
                            };
                            let ch = char::from_u32(code)
                                .ok_or_else(|| "invalid unicode scalar".to_string())?;
                            out.push(ch);
                        }
                        _ => return Err("invalid escape character".to_string()),
                    }
                    seg_start = self.pos;
                }
                0x00..=0x1F => {
                    return Err("unescaped control character in string".to_string());
                }
                _ => {
                    self.pos += 1;
                }
            }
        }
    }

    fn parse_number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err("leading zero in number".to_string());
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err("invalid number".to_string()),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("missing fraction digits".to_string());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("missing exponent digits".to_string());
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(Json::Number(self.src[start..self.pos].to_string()))
    }

    fn parse_value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("json nesting too deep".to_string());
        }
        self.skip_ws();
        match self.peek() {
            None => Err("unexpected end of json".to_string()),
            Some(b'n') => {
                if self.src[self.pos..].starts_with("null") {
                    self.pos += 4;
                    Ok(Json::Null)
                } else {
                    Err("invalid literal".to_string())
                }
            }
            Some(b't') => {
                if self.src[self.pos..].starts_with("true") {
                    self.pos += 4;
                    Ok(Json::Bool(true))
                } else {
                    Err("invalid literal".to_string())
                }
            }
            Some(b'f') => {
                if self.src[self.pos..].starts_with("false") {
                    self.pos += 5;
                    Ok(Json::Bool(false))
                } else {
                    Err("invalid literal".to_string())
                }
            }
            Some(b'"') => self.parse_string().map(Json::Str),
            Some(b'[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                loop {
                    items.push(self.parse_value(depth + 1)?);
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => {
                            self.pos += 1;
                            self.skip_ws();
                        }
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Json::Arr(items));
                        }
                        _ => return Err("expected ',' or ']' in array".to_string()),
                    }
                }
            }
            Some(b'{') => {
                self.pos += 1;
                let mut map = BTreeMap::new();
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(Json::Obj(map));
                }
                loop {
                    self.skip_ws();
                    if self.peek() != Some(b'"') {
                        return Err("object key must be string".to_string());
                    }
                    let key = self.parse_string()?;
                    self.skip_ws();
                    self.expect_byte(b':')?;
                    let val = self.parse_value(depth + 1)?;
                    map.insert(key, val);
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => {
                            self.pos += 1;
                            self.skip_ws();
                        }
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(Json::Obj(map));
                        }
                        _ => return Err("expected ',' or '}' in object".to_string()),
                    }
                }
            }
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(_) => Err(format!("unexpected byte at {}", self.pos)),
        }
    }

    fn parse_root(&mut self) -> Result<Json, String> {
        let v = self.parse_value(0)?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err("trailing characters after json value".to_string());
        }
        Ok(v)
    }
}

fn opt_string(obj: &BTreeMap<String, Json>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

fn non_negative_u64_field(
    obj: &BTreeMap<String, Json>,
    key: &str,
    default: u64,
) -> Result<u64, String> {
    match obj.get(key) {
        None | Some(Json::Null) => Ok(default),
        Some(Json::Number(tok)) => tok
            .parse::<u64>()
            .map_err(|_| format!("field '{key}' must be a non-negative integer")),
        Some(_) => Err(format!("field '{key}' must be a non-negative integer")),
    }
}

pub fn parse_picker_result(json: &str) -> Result<PickerBatchResult, String> {
    let mut parser = JsonParser::new(json);
    let root = parser.parse_root()?;
    let Json::Obj(obj) = root else {
        return Err("picker result root must be an object".to_string());
    };
    let request_id = opt_string(&obj, "requestId")?.unwrap_or_default();
    if request_id.is_empty() {
        return Err("missing requestId".to_string());
    }
    let status = match obj.get("status") {
        None | Some(Json::Null) => PickerStatus::Unknown,
        Some(Json::Str(s)) => PickerStatus::from_str(s),
        Some(_) => return Err("field 'status' must be a string".to_string()),
    };
    let error_code = opt_string(&obj, "errorCode")?.unwrap_or_default();
    let skipped = non_negative_u64_field(&obj, "skipped", 0)?;
    let failed = non_negative_u64_field(&obj, "failed", 0)?;
    let mut files = Vec::new();
    match obj.get("files") {
        None | Some(Json::Null) => {}
        Some(Json::Arr(arr)) => {
            for item in arr {
                let Json::Obj(fobj) = item else {
                    return Err("each file entry must be an object".to_string());
                };
                let path = opt_string(fobj, "path")?.unwrap_or_default();
                if path.is_empty() {
                    return Err("file entry missing non-empty path".to_string());
                }
                let name = match opt_string(fobj, "name")? {
                    Some(n) => n,
                    None => Path::new(&path)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "document".to_string()),
                };
                let size = non_negative_u64_field(fobj, "size", 0)?;
                files.push(StagedFile { path, name, size });
            }
        }
        Some(_) => return Err("field 'files' must be an array".to_string()),
    }
    Ok(PickerBatchResult {
        request_id,
        status,
        error_code,
        skipped,
        failed,
        files,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafPending {
    pub request_id: String,
    pub owner_device: String,
    pub remote_dir: String,
    pub batch_dir: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardReason {
    PendingCleared,
    StaleRequestId,
    OwnerChanged,
    RemoteDirChanged,
    RemoteNotUsable,
    Cancelled,
    Aborted,
    ErrorStatus,
    EmptyResult,
    UnsafePath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafUploadDecision {
    DiscardAndCleanup {
        dir_to_clean: Option<PathBuf>,
        reason: DiscardReason,
    },
    UploadStaged {
        files: Vec<PathBuf>,
        dir_to_clean_after: Option<PathBuf>,
    },
}

pub struct SafPlanInput<'a> {
    pub result: &'a PickerBatchResult,
    pub pending: Option<&'a SafPending>,
    pub current_owner_device: Option<&'a str>,
    pub current_remote_path: &'a str,
    pub can_use_remote: bool,
    pub local_root: &'a Path,
}

pub fn plan_saf_upload(input: &SafPlanInput<'_>) -> SafUploadDecision {
    let Some(pending) = input.pending else {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: None,
            reason: DiscardReason::PendingCleared,
        };
    };
    if input.result.request_id != pending.request_id {
        // Never touch the current pending batch on a late stale result.
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: None,
            reason: DiscardReason::StaleRequestId,
        };
    }
    let verified_batch_dir = if is_safe_batch_cleanup_dir(input.local_root, &pending.batch_dir) {
        Some(pending.batch_dir.clone())
    } else {
        None
    };
    let status_reason = match input.result.status {
        PickerStatus::Ok | PickerStatus::Partial => None,
        PickerStatus::Cancelled => Some(DiscardReason::Cancelled),
        PickerStatus::Aborted => Some(DiscardReason::Aborted),
        PickerStatus::Error | PickerStatus::Unknown => Some(DiscardReason::ErrorStatus),
    };
    if let Some(reason) = status_reason {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: verified_batch_dir,
            reason,
        };
    }
    if !input.can_use_remote {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: verified_batch_dir,
            reason: DiscardReason::RemoteNotUsable,
        };
    }
    if input.current_owner_device != Some(pending.owner_device.as_str()) {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: verified_batch_dir,
            reason: DiscardReason::OwnerChanged,
        };
    }
    if input.current_remote_path != pending.remote_dir {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: verified_batch_dir,
            reason: DiscardReason::RemoteDirChanged,
        };
    }
    let Some(batch_dir) = verified_batch_dir else {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: None,
            reason: DiscardReason::UnsafePath,
        };
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for f in &input.result.files {
        let p = Path::new(&f.path);
        if is_safe_staged_file(input.local_root, p) && !files.iter().any(|seen| seen == p) {
            files.push(p.to_path_buf());
        }
    }
    if files.is_empty() {
        return SafUploadDecision::DiscardAndCleanup {
            dir_to_clean: Some(batch_dir),
            reason: DiscardReason::EmptyResult,
        };
    }
    SafUploadDecision::UploadStaged {
        files,
        dir_to_clean_after: Some(batch_dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempTree {
        root: PathBuf,
    }

    impl TempTree {
        fn new(tag: &str) -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "safplan-test-{tag}-{}-{id}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&root).expect("create temp root");
            let canon = std::fs::canonicalize(&root).expect("canonical temp root");
            Self { root: canon }
        }

        fn batch_dir(&self, name: &str) -> PathBuf {
            let b = staging_root(&self.root).join(name);
            std::fs::create_dir_all(&b).unwrap();
            b
        }

        fn staged_file(&self, batch: &str, item: &str, name: &str, bytes: &[u8]) -> PathBuf {
            let dir = staging_root(&self.root).join(batch).join(item);
            std::fs::create_dir_all(&dir).unwrap();
            let f = dir.join(name);
            std::fs::write(&f, bytes).unwrap();
            std::fs::canonicalize(&f).unwrap()
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn batch_json(req: &str, status: &str, files: &str) -> String {
        format!(
            r#"{{"requestId":"{req}","status":"{status}","errorCode":"","skipped":0,"failed":0,"files":{files}}}"#
        )
    }

    fn make_pending(req: &str, owner: &str, remote: &str, batch: &Path) -> SafPending {
        SafPending {
            request_id: req.to_string(),
            owner_device: owner.to_string(),
            remote_dir: remote.to_string(),
            batch_dir: batch.to_path_buf(),
        }
    }

    #[test]
    fn constants_have_expected_values() {
        assert_eq!(STAGING_DIR_NAME, ".saf-staging");
        assert_eq!(MAX_SELECTION_FILES, 200);
        assert_eq!(MIN_FREE_BYTES, 64 * 1024 * 1024);
        assert_eq!(MAX_NAME_UTF8_BYTES, 180);
        assert_eq!(STALE_STAGING_MAX_AGE_MS, 86_400_000);
        assert_eq!(
            staging_root(Path::new("/data/local")),
            PathBuf::from("/data/local/.saf-staging")
        );
    }

    #[test]
    fn sanitize_replaces_forbidden_and_control_chars() {
        assert_eq!(
            sanitize_name("a/b\\c:d*e?f\"g<h>i|j\u{0000}\u{0007}\u{007f}\u{009f}"),
            "a_b_c_d_e_f_g_h_i_j____"
        );
    }

    #[test]
    fn sanitize_strips_trailing_dots_and_spaces() {
        assert_eq!(sanitize_name("report.pdf. "), "report.pdf");
        assert_eq!(sanitize_name("name..."), "name");
        assert_eq!(sanitize_name("  keep leading.txt"), "  keep leading.txt");
    }

    #[test]
    fn sanitize_dot_dotdot_and_empty_become_document() {
        assert_eq!(sanitize_name(""), "document");
        assert_eq!(sanitize_name("."), "document");
        assert_eq!(sanitize_name(".."), "document");
        assert_eq!(sanitize_name(" / "), " _");
        assert_eq!(sanitize_name("   ...   "), "document");
    }

    #[test]
    fn sanitize_pure_dots_and_slashes() {
        assert_eq!(sanitize_name("..."), "document");
        assert_eq!(sanitize_name("///"), "___");
        assert_eq!(sanitize_name("\n\t\r"), "___");
    }

    #[test]
    fn sanitize_long_chinese_with_extension_preserves_ext_and_utf8() {
        let stem = "文".repeat(100);
        let raw = format!("{stem}.mp4");
        let out = sanitize_name(&raw);
        assert!(out.len() <= MAX_NAME_UTF8_BYTES);
        assert!(out.ends_with(".mp4"));
        assert_eq!(std::str::from_utf8(out.as_bytes()).unwrap(), out);
        assert_eq!(out, format!("{}{}", "文".repeat((180 - 4) / 3), ".mp4"));
    }

    #[test]
    fn sanitize_long_ascii_preserves_extension() {
        let raw = format!("{}.zip", "a".repeat(300));
        let out = sanitize_name(&raw);
        assert_eq!(out.len(), 180);
        assert!(out.ends_with(".zip"));
        assert_eq!(out.len(), 176 + 4);
    }

    #[test]
    fn sanitize_long_extension_over_20_bytes_not_preserved() {
        let raw = format!("{}.{}", "a".repeat(200), "b".repeat(30));
        let out = sanitize_name(&raw);
        assert!(out.len() <= 180);
        assert_eq!(out.len(), 180);
        assert!(out.chars().all(|c| c == 'a'));
    }

    #[test]
    fn sanitize_emoji_boundary_not_split() {
        // 45 emoji = 180 bytes; 46 emoji = 184 bytes -> cut to 45 when no ext.
        let raw = "😀".repeat(46);
        let out = sanitize_name(&raw);
        assert_eq!(out.chars().count(), 45);
        assert_eq!(out.len(), 180);
        // With extension, budget 176 fits exactly 44 emoji (176 bytes).
        let raw_ext = format!("{}.png", "🚀".repeat(50));
        let out_ext = sanitize_name(&raw_ext);
        assert_eq!(out_ext.len(), 176 + 4);
        assert!(out_ext.ends_with(".png"));
        assert!(std::str::from_utf8(out_ext.as_bytes()).is_ok());
    }

    #[test]
    fn sanitize_hidden_file_dot_at_index_zero_truncates_whole() {
        let raw = format!(".{}", "a".repeat(250));
        let out = sanitize_name(&raw);
        assert_eq!(out.len(), 180);
        assert!(out.starts_with('.'));
    }

    #[test]
    fn local_listing_entry_filters_staging_only() {
        assert!(!is_local_listing_entry(".saf-staging"));
        assert!(is_local_listing_entry("Documents"));
        assert!(is_local_listing_entry(".saf-staging2"));
        assert!(is_local_listing_entry(""));
    }

    #[test]
    fn safe_batch_cleanup_accepts_only_direct_batch_dir() {
        let t = TempTree::new("batch-safe");
        let b = t.batch_dir("batch-1");
        let item = b.join("item0");
        std::fs::create_dir_all(&item).unwrap();
        let plain = t.root.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let sroot = staging_root(&t.root);

        assert!(is_safe_batch_cleanup_dir(&t.root, &b));
        assert!(!is_safe_batch_cleanup_dir(&t.root, &t.root));
        assert!(!is_safe_batch_cleanup_dir(&t.root, &sroot));
        assert!(!is_safe_batch_cleanup_dir(&t.root, &item));
        assert!(!is_safe_batch_cleanup_dir(&t.root, &plain));
        assert!(!is_safe_batch_cleanup_dir(
            &t.root,
            &t.root.join("does-not-exist")
        ));
    }

    #[test]
    fn safe_batch_cleanup_rejects_dotdot_escape_and_non_dir() {
        let t = TempTree::new("batch-dotdot");
        let b = t.batch_dir("batch-1");
        std::fs::write(b.join("a-file"), b"x").unwrap();
        assert!(!is_safe_batch_cleanup_dir(
            &t.root,
            &b.join("..").join("..")
        ));
        assert!(!is_safe_batch_cleanup_dir(
            &t.root,
            &staging_root(&t.root).join("..")
        ));
        assert!(!is_safe_batch_cleanup_dir(&t.root, &b.join("a-file")));
        assert!(is_safe_batch_cleanup_dir(
            &t.root,
            &staging_root(&t.root)
                .join("batch-1")
                .join("..")
                .join("batch-1")
        ));
    }

    #[test]
    fn safe_batch_cleanup_rejects_symlink_candidate() {
        let t = TempTree::new("batch-symlink");
        let outside = TempTree::new("outside");
        let link = staging_root(&t.root).join("link-batch");
        std::fs::create_dir_all(staging_root(&t.root)).unwrap();
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(outside.root.join("nonexistent"), &link)
            .or_else(|_| std::os::unix::fs::symlink(&outside.root, &link));
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&outside.root, &link);
        #[cfg(not(any(unix, windows)))]
        let made: std::io::Result<()> = Err(std::io::Error::other("unsupported"));
        if made.is_ok() {
            assert!(!is_safe_batch_cleanup_dir(&t.root, &link));
        }
    }

    #[test]
    fn is_safe_staged_file_checks_regular_file_inside_staging() {
        let t = TempTree::new("staged-file");
        let f = t.staged_file("b1", "i0", "a.txt", b"hello");
        assert!(is_safe_staged_file(&t.root, &f));
        assert!(!is_safe_staged_file(
            &t.root,
            &staging_root(&t.root).join("b1")
        ));
        let outside = t.root.join("outside.txt");
        std::fs::write(&outside, b"secret").unwrap();
        assert!(!is_safe_staged_file(&t.root, &outside));
        assert!(!is_safe_staged_file(
            &t.root,
            &staging_root(&t.root).join("b1/i0/../../outside.txt")
        ));
        assert!(!is_safe_staged_file(&t.root, &t.root.join("nope.txt")));
    }

    #[test]
    fn picker_status_mapping() {
        assert_eq!(PickerStatus::from_str("ok"), PickerStatus::Ok);
        assert_eq!(PickerStatus::parse("partial"), PickerStatus::Partial);
        assert_eq!(PickerStatus::from_str("cancelled"), PickerStatus::Cancelled);
        assert_eq!(PickerStatus::from_str("error"), PickerStatus::Error);
        assert_eq!(PickerStatus::from_str("aborted"), PickerStatus::Aborted);
        assert_eq!(PickerStatus::from_str("OK"), PickerStatus::Unknown);
        assert_eq!(PickerStatus::from_str(""), PickerStatus::Unknown);
        assert_eq!(PickerStatus::from_str("weird"), PickerStatus::Unknown);
    }

    #[test]
    fn parse_full_ok_result() {
        let j = r#"{"requestId":"r-1","status":"ok","errorCode":"","skipped":3,"failed":0,"files":[{"path":"/tmp/a.txt","name":"a.txt","size":42}]}"#;
        let r = parse_picker_result(j).unwrap();
        assert_eq!(r.request_id, "r-1");
        assert_eq!(r.status, PickerStatus::Ok);
        assert_eq!(r.error_code, "");
        assert_eq!(r.skipped, 3);
        assert_eq!(r.failed, 0);
        assert_eq!(
            r.files,
            vec![StagedFile {
                path: "/tmp/a.txt".to_string(),
                name: "a.txt".to_string(),
                size: 42
            }]
        );
    }

    #[test]
    fn parse_size_above_2_pow_53_exact_precision() {
        let j = r#"{"requestId":"big","status":"ok","files":[{"path":"/s/a.bin","name":"a.bin","size":9007199254740993}]}"#;
        let r = parse_picker_result(j).unwrap();
        assert_eq!(r.files[0].size, 9_007_199_254_740_993u64);
        assert_eq!(r.files[0].size, (1u64 << 53) + 1);
        // Also near u64::MAX.
        let j2 = r#"{"requestId":"big2","status":"ok","files":[{"path":"/s/b.bin","size":18446744073709551615}]}"#;
        let r2 = parse_picker_result(j2).unwrap();
        assert_eq!(r2.files[0].size, u64::MAX);
        assert_eq!(r2.files[0].name, "b.bin");
    }

    #[test]
    fn parse_unicode_escapes_and_surrogate_pairs() {
        let j = r#"{"requestId":"\u4e2d\u6587\ud83d\ude00","status":"ok","errorCode":"a\"b\\c\/d\b\f\n\r\t","files":[{"path":"/p","name":"e\u00e9","size":0}]}"#;
        let r = parse_picker_result(j).unwrap();
        assert_eq!(r.request_id, "中文😀");
        assert_eq!(r.error_code, "a\"b\\c/d\u{0008}\u{000c}\n\r\t");
        assert_eq!(r.files[0].name, "eé");
        assert_eq!(r.files[0].size, 0);
        // Zero-byte file is valid.
        assert!(r.files[0].name == "eé");
    }

    #[test]
    fn parse_missing_name_derives_from_path() {
        let j = r#"{"requestId":"r","status":"partial","files":[{"path":"/a/b/c.txt","size":7}]}"#;
        let r = parse_picker_result(j).unwrap();
        assert_eq!(r.files[0].name, "c.txt");
        assert_eq!(r.skipped, 0);
        assert_eq!(r.failed, 0);
    }

    #[test]
    fn parse_rejects_missing_or_empty_request_id() {
        assert!(parse_picker_result(r#"{"status":"ok","files":[]}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"","status":"ok"}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":null,"status":"ok"}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":123,"status":"ok"}"#).is_err());
    }

    #[test]
    fn parse_unknown_status_maps_to_unknown_variant() {
        let r = parse_picker_result(r#"{"requestId":"x","status":"surprise"}"#).unwrap();
        assert_eq!(r.status, PickerStatus::Unknown);
        let r2 = parse_picker_result(r#"{"requestId":"x"}"#).unwrap();
        assert_eq!(r2.status, PickerStatus::Unknown);
    }

    #[test]
    fn parse_rejects_negative_or_non_integer_counts() {
        assert!(parse_picker_result(r#"{"requestId":"x","skipped":-1}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x","failed":1.5}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x","skipped":1e2}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x","skipped":"3"}"#).is_err());
        assert!(
            parse_picker_result(r#"{"requestId":"x","files":[{"path":"/a","size":-5}]}"#).is_err()
        );
        assert!(
            parse_picker_result(r#"{"requestId":"x","files":[{"path":"/a","size":1.25}]}"#)
                .is_err()
        );
        assert!(parse_picker_result(r#"{"requestId":"x","files":[{"path":""}]}"#).is_err());
    }

    #[test]
    fn parse_rejects_invalid_unicode_surrogates_and_hex() {
        assert!(parse_picker_result(r#"{"requestId":"\ud83d"}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"\ud83d\u0041"}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"\ude00"}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"\uZZZZ"}"#).is_err());
        assert!(parse_picker_result("{\"requestId\":\"a\nb\"}").is_err());
    }

    #[test]
    fn parse_rejects_trailing_garbage_and_bad_numbers() {
        assert!(parse_picker_result(r#"{"requestId":"x"} extra"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x",}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x","skipped":01}"#).is_err());
        assert!(parse_picker_result(r#"{"requestId":"x","skipped":+1}"#).is_err());
        assert!(parse_picker_result(r#"[1,2,3]"#).is_err());
        assert!(parse_picker_result("").is_err());
    }

    #[test]
    fn parse_depth_limit_blocks_deep_nesting() {
        let deep = format!("{}\"x\"{}", "[".repeat(200), "]".repeat(200));
        assert!(parse_picker_result(&deep).is_err());
        let mut obj = String::from(r#"{"requestId":"deep","extra":"#);
        obj.push_str(&"[".repeat(100));
        obj.push_str(&"]".repeat(100));
        obj.push_str(r#"}"#);
        assert!(parse_picker_result(&obj).is_err());
        // Reasonable nesting still accepted.
        let ok = format!(
            "{{\"requestId\":\"ok\",\"extra\":{}}}",
            "[".repeat(10) + &"]".repeat(10)
        );
        assert_eq!(parse_picker_result(&ok).unwrap().request_id, "ok");
    }

    #[test]
    fn parse_never_panics_on_truncations_and_fuzz_bytes() {
        let sample = r#"{"requestId":"req\ud83d\ude00","status":"partial","errorCode":"e\n","skipped":12,"failed":1,"files":[{"path":"/tmp/中文😀.bin","name":"名\"x","size":9007199254740993},{"path":"/p2","size":0}]}"#;
        for (i, _) in sample
            .char_indices()
            .chain(std::iter::once((sample.len(), '\0')))
        {
            let _ = parse_picker_result(&sample[..i]);
        }
        // Deterministic pseudo-random garbage strings.
        let mut state: u64 = 0x123456789abcdef0;
        for _ in 0..3000 {
            let mut s = String::new();
            let len = (state % 80) as usize;
            for _ in 0..len {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let choices = [
                    '{', '}', '[', ']', ':', ',', '"', '\\', 'u', '0', '9', '-', '.', 'e', 'n',
                    't', 'r', 'f', ' ', '\n', '中', '😀', '\u{0000}',
                ];
                let idx = ((state >> 32) as usize) % choices.len();
                s.push(choices[idx]);
            }
            let _ = parse_picker_result(&s);
        }
    }

    #[test]
    fn plan_pending_cleared_discards_with_none_dir() {
        let t = TempTree::new("pending-none");
        let res = parse_picker_result(&batch_json("r1", "ok", "[]")).unwrap();
        let input = SafPlanInput {
            result: &res,
            pending: None,
            current_owner_device: Some("devA"),
            current_remote_path: "/docs",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: None,
                reason: DiscardReason::PendingCleared,
            }
        );
    }

    #[test]
    fn plan_cross_device_owner_changed_discards_and_cleans_original_batch() {
        let t = TempTree::new("owner-change");
        let b = t.batch_dir("batch-A");
        let f = t.staged_file("batch-A", "i0", "a.txt", b"data");
        let res = parse_picker_result(&batch_json(
            "r1",
            "ok",
            &format!(
                r#"[{{"path":"{}","name":"a.txt","size":4}}]"#,
                json_escape_path(&f)
            ),
        ))
        .unwrap();
        let pending = make_pending("r1", "device-A", "/docs", &b);
        for owner in [Some("device-B"), None] {
            let input = SafPlanInput {
                result: &res,
                pending: Some(&pending),
                current_owner_device: owner,
                current_remote_path: "/docs",
                can_use_remote: true,
                local_root: &t.root,
            };
            assert_eq!(
                plan_saf_upload(&input),
                SafUploadDecision::DiscardAndCleanup {
                    dir_to_clean: Some(b.clone()),
                    reason: DiscardReason::OwnerChanged,
                }
            );
        }
    }

    #[test]
    fn plan_same_device_remote_dir_changed_discards() {
        let t = TempTree::new("dir-change");
        let b = t.batch_dir("batch-A");
        let res = parse_picker_result(&batch_json("r1", "ok", "[]")).unwrap();
        let pending = make_pending("r1", "devA", "/dir1", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/dir2",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: Some(b.clone()),
                reason: DiscardReason::RemoteDirChanged,
            }
        );
    }

    #[test]
    fn plan_remote_not_usable_discards() {
        let t = TempTree::new("remote-not-usable");
        let b = t.batch_dir("batch-A");
        let res = parse_picker_result(&batch_json("r1", "ok", "[]")).unwrap();
        let pending = make_pending("r1", "devA", "/dir1", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/dir1",
            can_use_remote: false,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: Some(b.clone()),
                reason: DiscardReason::RemoteNotUsable,
            }
        );
    }

    #[test]
    fn plan_stale_request_id_never_cleans_current_pending_batch() {
        let t = TempTree::new("stale");
        let b = t.batch_dir("batch-new");
        let res = parse_picker_result(&batch_json("old-req", "ok", "[]")).unwrap();
        let pending = make_pending("new-req", "devA", "/dir1", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/dir1",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: None,
                reason: DiscardReason::StaleRequestId,
            }
        );
    }

    #[test]
    fn plan_cancelled_aborted_error_unknown_all_discard() {
        let t = TempTree::new("statuses");
        let b = t.batch_dir("batch-A");
        let pending = make_pending("r1", "devA", "/d", &b);
        for (status, expected) in [
            ("cancelled", DiscardReason::Cancelled),
            ("aborted", DiscardReason::Aborted),
            ("error", DiscardReason::ErrorStatus),
            ("something-else", DiscardReason::ErrorStatus),
        ] {
            let res = parse_picker_result(&batch_json("r1", status, "[]")).unwrap();
            let input = SafPlanInput {
                result: &res,
                pending: Some(&pending),
                current_owner_device: Some("devA"),
                current_remote_path: "/d",
                can_use_remote: true,
                local_root: &t.root,
            };
            assert_eq!(
                plan_saf_upload(&input),
                SafUploadDecision::DiscardAndCleanup {
                    dir_to_clean: Some(b.clone()),
                    reason: expected,
                }
            );
        }
    }

    #[test]
    fn plan_partial_success_uploads_only_valid_subset() {
        let t = TempTree::new("partial");
        let b = t.batch_dir("batch-A");
        let f1 = t.staged_file("batch-A", "i0", "ok1.bin", b"123");
        let outside = t.root.join("secret.txt");
        std::fs::write(&outside, b"nope").unwrap();
        let res_json = format!(
            r#"{{"requestId":"r1","status":"partial","errorCode":"no_space","skipped":2,"failed":1,"files":[{{"path":"{}","name":"ok1.bin","size":3}},{{"path":"{}","name":"secret.txt","size":4}}]}}"#,
            json_escape_path(&f1),
            json_escape_path(&outside)
        );
        let res = parse_picker_result(&res_json).unwrap();
        let pending = make_pending("r1", "devA", "/d", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/d",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::UploadStaged {
                files: vec![std::fs::canonicalize(&f1).unwrap()],
                dir_to_clean_after: Some(b.clone()),
            }
        );
    }

    #[test]
    fn plan_forged_paths_all_filtered_yields_empty_result_cleanup() {
        let t = TempTree::new("forged");
        let b = t.batch_dir("batch-A");
        let outside = t.root.join("outside.txt");
        std::fs::write(&outside, b"out").unwrap();
        let escape = staging_root(&t.root).join("batch-A/i0/../../../outside.txt");
        let res_json = format!(
            r#"{{"requestId":"r1","status":"ok","files":[{{"path":"{}","size":3}},{{"path":"{}","size":3}}]}}"#,
            json_escape_path(&outside),
            json_escape_path(&escape)
        );
        let res = parse_picker_result(&res_json).unwrap();
        let pending = make_pending("r1", "devA", "/d", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/d",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: Some(b.clone()),
                reason: DiscardReason::EmptyResult,
            }
        );
    }

    #[test]
    fn plan_unsafe_pending_batch_dir_refuses_upload_and_cleanup() {
        let t = TempTree::new("unsafe-pending");
        let f = t.staged_file("batch-A", "i0", "ok.bin", b"abc");
        let res = parse_picker_result(&format!(
            r#"{{"requestId":"r1","status":"ok","files":[{{"path":"{}","size":3}}]}}"#,
            json_escape_path(&f)
        ))
        .unwrap();
        // pending.batch_dir points at local_root itself (not a batch dir).
        let pending = make_pending("r1", "devA", "/d", &t.root);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/d",
            can_use_remote: true,
            local_root: &t.root,
        };
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::DiscardAndCleanup {
                dir_to_clean: None,
                reason: DiscardReason::UnsafePath,
            }
        );
    }

    #[test]
    fn plan_valid_upload_returns_files_and_batch_cleanup_dir() {
        let t = TempTree::new("valid-upload");
        let b = t.batch_dir("batch-A");
        let f1 = t.staged_file("batch-A", "0_ab", "a.txt", b"hello");
        let f2 = t.staged_file("batch-A", "1_cd", "空 白.bin", b""); // 0-byte file kept
        let res = parse_picker_result(&format!(
            r#"{{"requestId":"r1","status":"ok","errorCode":"","skipped":0,"failed":0,"files":[{{"path":"{}","name":"a.txt","size":5}},{{"path":"{}","name":"空 白.bin","size":0}}]}}"#,
            json_escape_path(&f1),
            json_escape_path(&f2)
        ))
        .unwrap();
        let pending = make_pending("r1", "devA", "/remote/target", &b);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/remote/target",
            can_use_remote: true,
            local_root: &t.root,
        };
        let canon1 = std::fs::canonicalize(&f1).unwrap();
        let canon2 = std::fs::canonicalize(&f2).unwrap();
        assert_eq!(
            plan_saf_upload(&input),
            SafUploadDecision::UploadStaged {
                files: vec![canon1, canon2],
                dir_to_clean_after: Some(b.clone()),
            }
        );
    }

    #[test]
    fn plan_ignores_json_paths_for_cleanup_when_batch_is_external() {
        let t = TempTree::new("no-json-path-delete");
        let outside_dir = TempTree::new("victim");
        let victim_file = outside_dir.root.join("keep.txt");
        std::fs::write(&victim_file, b"keep").unwrap();
        let res = parse_picker_result(&format!(
            r#"{{"requestId":"r1","status":"cancelled","files":[{{"path":"{}","size":1}}]}}"#,
            json_escape_path(&victim_file)
        ))
        .unwrap();
        let pending = make_pending("r1", "devA", "/d", &outside_dir.root);
        let input = SafPlanInput {
            result: &res,
            pending: Some(&pending),
            current_owner_device: Some("devA"),
            current_remote_path: "/d",
            can_use_remote: true,
            local_root: &t.root,
        };
        let decision = plan_saf_upload(&input);
        match decision {
            SafUploadDecision::DiscardAndCleanup { dir_to_clean, .. } => {
                assert!(dir_to_clean.is_none());
            }
            other => panic!("expected discard, got {other:?}"),
        }
        assert!(victim_file.exists());
    }

    fn json_escape_path(p: &Path) -> String {
        let s = p.to_string_lossy();
        let mut out = String::new();
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out
    }
}
