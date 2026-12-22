//! Android clipboard item / Uri / MediaStore bridges for the clipboard backend.
//! All JNI calls stay inside `cfg(target_os = "android")` with host stubs.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardItemInfo {
    pub text: Option<String>,
    pub uri: Option<String>,
    pub mime_type: Option<String>,
    pub display_name: Option<String>,
    pub size_bytes: Option<u64>,
}

/// Sibling `.part` path used while streaming a Uri to disk.
fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

pub fn read_clipboard_items() -> Vec<ClipboardItemInfo> {
    imp::read_clipboard_items()
}

pub fn read_uri_bytes(uri_str: &str, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    imp::read_uri_bytes(uri_str, max_bytes)
}

pub fn read_uri_to_file(uri_str: &str, dest: &Path, max_bytes: u64) -> anyhow::Result<u64> {
    imp::read_uri_to_file(uri_str, dest, max_bytes)
}

pub fn set_clipboard_image_png(png_bytes: &[u8], display_name: &str) -> anyhow::Result<String> {
    imp::set_clipboard_image_png(png_bytes, display_name)
}

pub fn set_clipboard_uris(uris: &[String], label: &str) -> bool {
    imp::set_clipboard_uris(uris, label)
}

#[cfg(not(target_os = "android"))]
mod imp {
    use super::ClipboardItemInfo;
    use std::path::Path;

    pub fn read_clipboard_items() -> Vec<ClipboardItemInfo> {
        Vec::new()
    }

    pub fn read_uri_bytes(_uri_str: &str, _max_bytes: u64) -> anyhow::Result<Vec<u8>> {
        Err(anyhow::anyhow!("仅 Android 支持"))
    }

    pub fn read_uri_to_file(_uri_str: &str, _dest: &Path, _max_bytes: u64) -> anyhow::Result<u64> {
        Err(anyhow::anyhow!("仅 Android 支持"))
    }

    pub fn set_clipboard_image_png(
        _png_bytes: &[u8],
        _display_name: &str,
    ) -> anyhow::Result<String> {
        Err(anyhow::anyhow!("仅 Android 支持"))
    }

    pub fn set_clipboard_uris(_uris: &[String], _label: &str) -> bool {
        false
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::{ClipboardItemInfo, part_path};
    use crate::intent;
    use anyhow::{Context, Result, anyhow, ensure};
    use jni::Env;
    use jni::objects::{JObject, JString, JValue};
    use jni::refs::Reference as _;
    use std::fs::File;
    use std::io::Write as _;
    use std::path::Path;

    const READ_CHUNK: usize = 65_536;
    const WRITE_CHUNK: usize = 65_536;

    fn with_env<T>(f: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> Result<T>) -> Result<T> {
        let native = intent::installed();
        let vm = native.vm.cast::<jni::sys::JavaVM>();
        let activity_raw = native.activity.cast::<jni::sys::_jobject>();
        ensure!(
            !vm.is_null() && !activity_raw.is_null(),
            "Android 运行环境尚未就绪"
        );
        // SAFETY: pointers come from AndroidApp and remain valid for app lifetime.
        let vm = unsafe { jni::JavaVM::from_raw(vm) };
        vm.attach_current_thread(|env| -> Result<T> {
            // SAFETY: borrowed unowned global Activity reference; never deleted.
            let activity = unsafe { JObject::from_raw(env, activity_raw) };
            let result = f(env, &activity);
            if result.is_err() && env.exception_check() {
                env.exception_clear();
            }
            result
        })
    }

    fn app_context<'local>(
        env: &mut Env<'local>,
        activity: &JObject<'_>,
    ) -> Result<JObject<'local>> {
        Ok(env
            .call_method(
                activity,
                jni::jni_str!("getApplicationContext"),
                jni::jni_sig!("()Landroid/content/Context;"),
                &[],
            )?
            .l()?)
    }

    fn content_resolver<'local>(
        env: &mut Env<'local>,
        context: &JObject<'_>,
    ) -> Result<JObject<'local>> {
        Ok(env
            .call_method(
                context,
                jni::jni_str!("getContentResolver"),
                jni::jni_sig!("()Landroid/content/ContentResolver;"),
                &[],
            )?
            .l()?)
    }

    fn clipboard_manager<'local>(
        env: &mut Env<'local>,
        context: &JObject<'_>,
    ) -> Result<JObject<'local>> {
        let service = env.new_string("clipboard")?;
        Ok(env
            .call_method(
                context,
                jni::jni_str!("getSystemService"),
                jni::jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
                &[JValue::Object(&service)],
            )?
            .l()?)
    }

    fn optional_string(env: &mut Env<'_>, obj: JObject<'_>) -> Result<Option<String>> {
        if obj.is_null() {
            return Ok(None);
        }
        let string: JString = env.cast_local::<JString>(obj)?;
        let value = string.try_to_string(env)?;
        Ok(if value.is_empty() { None } else { Some(value) })
    }

    fn parse_uri<'local>(env: &mut Env<'local>, uri_str: &str) -> Result<JObject<'local>> {
        ensure!(!uri_str.is_empty(), "Uri 为空");
        let value = env.new_string(uri_str)?;
        let uri = env
            .call_static_method(
                jni::jni_str!("android/net/Uri"),
                jni::jni_str!("parse"),
                jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                &[JValue::Object(&value)],
            )?
            .l()?;
        ensure!(!uri.is_null(), "Uri 解析失败");
        Ok(uri)
    }

    fn read_one_item(
        env: &mut Env<'_>,
        clip: &JObject<'_>,
        resolver: &JObject<'_>,
        index: i32,
    ) -> Result<ClipboardItemInfo> {
        let item = env
            .call_method(
                clip,
                jni::jni_str!("getItemAt"),
                jni::jni_sig!("(I)Landroid/content/ClipData$Item;"),
                &[JValue::Int(index)],
            )?
            .l()?;
        let mut info = ClipboardItemInfo::default();
        if item.is_null() {
            return Ok(info);
        }
        let text_obj = env
            .call_method(
                &item,
                jni::jni_str!("getText"),
                jni::jni_sig!("()Ljava/lang/CharSequence;"),
                &[],
            )?
            .l()?;
        if !text_obj.is_null() {
            let s = env
                .call_method(
                    &text_obj,
                    jni::jni_str!("toString"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            info.text = optional_string(env, s)?;
        }

        let uri = env
            .call_method(
                &item,
                jni::jni_str!("getUri"),
                jni::jni_sig!("()Landroid/net/Uri;"),
                &[],
            )?
            .l()?;
        if !uri.is_null() {
            let uri_str_obj = env
                .call_method(
                    &uri,
                    jni::jni_str!("toString"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            info.uri = optional_string(env, uri_str_obj)?;

            let mime = env
                .call_method(
                    resolver,
                    jni::jni_str!("getType"),
                    jni::jni_sig!("(Landroid/net/Uri;)Ljava/lang/String;"),
                    &[JValue::Object(&uri)],
                )?
                .l()?;
            info.mime_type = optional_string(env, mime)?;

            let col_name = env.new_string("_display_name")?;
            let col_size = env.new_string("_size")?;
            let projection =
                env.new_object_array(2, jni::jni_str!("java/lang/String"), JObject::null())?;
            let col0_obj: &JObject<'_> = &col_name;
            let col1_obj: &JObject<'_> = &col_size;
            projection.set_element(env, 0, col0_obj)?;
            projection.set_element(env, 1, col1_obj)?;
            let proj_obj: &JObject<'_> = &projection;
            let null_obj = JObject::null();
            let cursor = env
                .call_method(
                    resolver,
                    jni::jni_str!("query"),
                    jni::jni_sig!(
                        "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;"
                    ),
                    &[
                        JValue::Object(&uri),
                        JValue::Object(proj_obj),
                        JValue::Object(&null_obj),
                        JValue::Object(&null_obj),
                        JValue::Object(&null_obj),
                    ],
                )?
                .l()?;
            if !cursor.is_null() {
                let query_inner: Result<(Option<String>, Option<u64>)> = (|| {
                    let has_row = env
                        .call_method(
                            &cursor,
                            jni::jni_str!("moveToFirst"),
                            jni::jni_sig!("()Z"),
                            &[],
                        )?
                        .z()?;
                    if !has_row {
                        return Ok((None, None));
                    }
                    let name = {
                        let is_null = env
                            .call_method(
                                &cursor,
                                jni::jni_str!("isNull"),
                                jni::jni_sig!("(I)Z"),
                                &[JValue::Int(0)],
                            )?
                            .z()?;
                        if is_null {
                            None
                        } else {
                            let s = env
                                .call_method(
                                    &cursor,
                                    jni::jni_str!("getString"),
                                    jni::jni_sig!("(I)Ljava/lang/String;"),
                                    &[JValue::Int(0)],
                                )?
                                .l()?;
                            optional_string(env, s)?
                        }
                    };
                    let size = {
                        let is_null = env
                            .call_method(
                                &cursor,
                                jni::jni_str!("isNull"),
                                jni::jni_sig!("(I)Z"),
                                &[JValue::Int(1)],
                            )?
                            .z()?;
                        if is_null {
                            None
                        } else {
                            let v = env
                                .call_method(
                                    &cursor,
                                    jni::jni_str!("getLong"),
                                    jni::jni_sig!("(I)J"),
                                    &[JValue::Int(1)],
                                )?
                                .j()?;
                            if v >= 0 { Some(v as u64) } else { None }
                        }
                    };
                    Ok((name, size))
                })();
                if env.exception_check() {
                    env.exception_clear();
                }
                let close_res =
                    env.call_method(&cursor, jni::jni_str!("close"), jni::jni_sig!("()V"), &[]);
                if close_res.is_err() && env.exception_check() {
                    env.exception_clear();
                }
                let (name, size) = query_inner?;
                info.display_name = name;
                info.size_bytes = size;
            }
        }
        Ok(info)
    }

    pub fn read_clipboard_items() -> Vec<ClipboardItemInfo> {
        with_env(|env, activity| {
            let context = app_context(env, activity)?;
            let manager = clipboard_manager(env, &context)?;
            let resolver = content_resolver(env, &context)?;
            let clip = env
                .call_method(
                    &manager,
                    jni::jni_str!("getPrimaryClip"),
                    jni::jni_sig!("()Landroid/content/ClipData;"),
                    &[],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(Vec::new());
            }
            let count = env
                .call_method(
                    &clip,
                    jni::jni_str!("getItemCount"),
                    jni::jni_sig!("()I"),
                    &[],
                )?
                .i()?
                .clamp(0, 256);
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                match read_one_item(env, &clip, &resolver, i) {
                    Ok(info) => out.push(info),
                    Err(error) => {
                        if env.exception_check() {
                            env.exception_clear();
                        }
                        log::debug!("clipboard item {i} read failed: {error:#}");
                    }
                }
            }
            Ok(out)
        })
        .unwrap_or_default()
    }

    fn open_input_stream<'local>(
        env: &mut Env<'local>,
        resolver: &JObject<'_>,
        uri_str: &str,
    ) -> Result<JObject<'local>> {
        let uri = parse_uri(env, uri_str)?;
        let stream = env
            .call_method(
                resolver,
                jni::jni_str!("openInputStream"),
                jni::jni_sig!("(Landroid/net/Uri;)Ljava/io/InputStream;"),
                &[JValue::Object(&uri)],
            )?
            .l()?;
        ensure!(!stream.is_null(), "无法打开文件流（可能被拒绝或已删除）");
        Ok(stream)
    }

    fn close_stream(env: &mut Env<'_>, stream: &JObject<'_>) {
        if env.exception_check() {
            env.exception_clear();
        }
        let _ = env.call_method(&stream, jni::jni_str!("close"), jni::jni_sig!("()V"), &[]);
        if env.exception_check() {
            env.exception_clear();
        }
    }

    pub fn read_uri_bytes(uri_str: &str, max_bytes: u64) -> Result<Vec<u8>> {
        with_env(|env, activity| {
            let context = app_context(env, activity)?;
            let resolver = content_resolver(env, &context)?;
            let stream = open_input_stream(env, &resolver, uri_str)?;
            let result: Result<Vec<u8>> = (|| {
                let arr = env.new_byte_array(READ_CHUNK)?;
                let mut out = Vec::new();
                let mut idle_reads = 0u32;
                loop {
                    let n = env
                        .call_method(
                            &stream,
                            jni::jni_str!("read"),
                            jni::jni_sig!("([B)I"),
                            &[JValue::Object(&arr)],
                        )?
                        .i()?;
                    if n < 0 {
                        break;
                    }
                    if n == 0 {
                        idle_reads += 1;
                        if idle_reads > 16 {
                            break;
                        }
                        continue;
                    }
                    idle_reads = 0;
                    let n = (n as usize).min(READ_CHUNK);
                    if out.len() as u64 + n as u64 > max_bytes {
                        return Err(anyhow!("文件大小超过允许上限"));
                    }
                    let buf = env.convert_byte_array(&arr)?;
                    out.extend_from_slice(&buf[..n]);
                }
                Ok(out)
            })();
            close_stream(env, &stream);
            result
        })
    }

    pub fn read_uri_to_file(uri_str: &str, dest: &Path, max_bytes: u64) -> Result<u64> {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let part = part_path(dest);
        let result = with_env(|env, activity| {
            let context = app_context(env, activity)?;
            let resolver = content_resolver(env, &context)?;
            let stream = open_input_stream(env, &resolver, uri_str)?;
            let result: Result<u64> = (|| {
                let mut file = File::create(&part)
                    .with_context(|| format!("无法创建临时文件 {}", part.display()))?;
                let arr = env.new_byte_array(READ_CHUNK)?;
                let mut total: u64 = 0;
                let mut idle_reads = 0u32;
                loop {
                    let n = env
                        .call_method(
                            &stream,
                            jni::jni_str!("read"),
                            jni::jni_sig!("([B)I"),
                            &[JValue::Object(&arr)],
                        )?
                        .i()?;
                    if n < 0 {
                        break;
                    }
                    if n == 0 {
                        idle_reads += 1;
                        if idle_reads > 16 {
                            break;
                        }
                        continue;
                    }
                    idle_reads = 0;
                    let n = (n as usize).min(READ_CHUNK);
                    total = total.saturating_add(n as u64);
                    ensure!(total <= max_bytes, "文件大小超过允许上限");
                    let buf = env.convert_byte_array(&arr)?;
                    file.write_all(&buf[..n])?;
                }
                file.flush()?;
                drop(file);
                Ok(total)
            })();
            close_stream(env, &stream);
            result
        });
        match result {
            Ok(total) => {
                if dest.exists() {
                    let _ = std::fs::remove_file(dest);
                }
                if let Err(error) = std::fs::rename(&part, dest) {
                    let _ = std::fs::remove_file(&part);
                    return Err(error.into());
                }
                Ok(total)
            }
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                Err(error)
            }
        }
    }

    pub fn set_clipboard_image_png(png_bytes: &[u8], display_name: &str) -> Result<String> {
        ensure!(!png_bytes.is_empty(), "图片数据为空");
        with_env(|env, activity| {
            let context = app_context(env, activity)?;
            let resolver = content_resolver(env, &context)?;
            let manager = clipboard_manager(env, &context)?;
            let collection = env
                .get_static_field(
                    jni::jni_str!("android/provider/MediaStore$Images$Media"),
                    jni::jni_str!("EXTERNAL_CONTENT_URI"),
                    jni::jni_sig!("Landroid/net/Uri;"),
                )?
                .l()?;
            ensure!(!collection.is_null(), "MediaStore 图片集合不可用");

            let values = env.new_object(
                jni::jni_str!("android/content/ContentValues"),
                jni::jni_sig!("()V"),
                &[],
            )?;
            let name = if display_name.trim().is_empty() {
                "clipboard.png"
            } else {
                display_name
            };
            for (key, value) in [("display_name", name), ("mime_type", "image/png")] {
                let k = env.new_string(key)?;
                let v = env.new_string(value)?;
                env.call_method(
                    &values,
                    jni::jni_str!("put"),
                    jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                    &[JValue::Object(&k), JValue::Object(&v)],
                )?;
            }

            let uri = env
                .call_method(
                    &resolver,
                    jni::jni_str!("insert"),
                    jni::jni_sig!(
                        "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;"
                    ),
                    &[JValue::Object(&collection), JValue::Object(&values)],
                )?
                .l()?;
            ensure!(!uri.is_null(), "MediaStore 创建图片失败");

            let write_result: Result<()> = (|| {
                let stream = env
                    .call_method(
                        &resolver,
                        jni::jni_str!("openOutputStream"),
                        jni::jni_sig!("(Landroid/net/Uri;)Ljava/io/OutputStream;"),
                        &[JValue::Object(&uri)],
                    )?
                    .l()?;
                ensure!(!stream.is_null(), "无法写入图片流");
                let inner: Result<()> = (|| {
                    for chunk in png_bytes.chunks(WRITE_CHUNK) {
                        let arr = env.byte_array_from_slice(chunk)?;
                        env.call_method(
                            &stream,
                            jni::jni_str!("write"),
                            jni::jni_sig!("([B)V"),
                            &[JValue::Object(&arr)],
                        )?;
                    }
                    env.call_method(&stream, jni::jni_str!("flush"), jni::jni_sig!("()V"), &[])?;
                    Ok(())
                })();
                close_stream(env, &stream);
                inner
            })();
            if let Err(error) = write_result {
                let null_obj = JObject::null();
                let _ = env.call_method(
                    &resolver,
                    jni::jni_str!("delete"),
                    jni::jni_sig!("(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I"),
                    &[
                        JValue::Object(&uri),
                        JValue::Object(&null_obj),
                        JValue::Object(&null_obj),
                    ],
                );
                if env.exception_check() {
                    env.exception_clear();
                }
                return Err(error);
            }

            let label = env.new_string(name)?;
            let clip = env
                .call_static_method(
                    jni::jni_str!("android/content/ClipData"),
                    jni::jni_str!("newUri"),
                    jni::jni_sig!(
                        "(Landroid/content/ContentResolver;Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;"
                    ),
                    &[
                        JValue::Object(&resolver),
                        JValue::Object(&label),
                        JValue::Object(&uri),
                    ],
                )?
                .l()?;
            ensure!(!clip.is_null(), "创建图片 ClipData 失败");
            env.call_method(
                &manager,
                jni::jni_str!("setPrimaryClip"),
                jni::jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;

            let uri_str_obj = env
                .call_method(
                    &uri,
                    jni::jni_str!("toString"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let text = optional_string(env, uri_str_obj)?.unwrap_or_default();
            Ok(text)
        })
    }

    pub fn set_clipboard_uris(uris: &[String], label: &str) -> bool {
        if uris.is_empty() {
            return false;
        }
        with_env(|env, activity| {
            let context = app_context(env, activity)?;
            let resolver = content_resolver(env, &context)?;
            let manager = clipboard_manager(env, &context)?;
            let first_uri = parse_uri(env, &uris[0])?;
            let label_j = env.new_string(label)?;
            let clip = env
                .call_static_method(
                    jni::jni_str!("android/content/ClipData"),
                    jni::jni_str!("newUri"),
                    jni::jni_sig!(
                        "(Landroid/content/ContentResolver;Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;"
                    ),
                    &[
                        JValue::Object(&resolver),
                        JValue::Object(&label_j),
                        JValue::Object(&first_uri),
                    ],
                )?
                .l()?;
            ensure!(!clip.is_null(), "创建文件 ClipData 失败");
            for uri_str in &uris[1..] {
                let uri = parse_uri(env, uri_str)?;
                let item = env.new_object(
                    jni::jni_str!("android/content/ClipData$Item"),
                    jni::jni_sig!("(Landroid/net/Uri;)V"),
                    &[JValue::Object(&uri)],
                )?;
                env.call_method(
                    &clip,
                    jni::jni_str!("addItem"),
                    jni::jni_sig!("(Landroid/content/ClipData$Item;)V"),
                    &[JValue::Object(&item)],
                )?;
            }
            env.call_method(
                &manager,
                jni::jni_str!("setPrimaryClip"),
                jni::jni_sig!("(Landroid/content/ClipData;)V"),
                &[JValue::Object(&clip)],
            )?;
            Ok(true)
        })
        .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_info_default_is_empty() {
        let info = ClipboardItemInfo::default();
        assert_eq!(info.text, None);
        assert_eq!(info.uri, None);
        assert_eq!(info.mime_type, None);
        assert_eq!(info.display_name, None);
        assert_eq!(info.size_bytes, None);
        let cloned = info.clone();
        assert_eq!(cloned, info);
    }

    #[test]
    fn part_path_appends_suffix_without_clobbering_extension() {
        let p = Path::new("C:/tmp/report.pdf");
        assert_eq!(part_path(p), PathBuf::from("C:/tmp/report.pdf.part"));
        let no_ext = Path::new("file");
        assert_eq!(part_path(no_ext), PathBuf::from("file.part"));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn host_stubs_are_safe() {
        assert!(read_clipboard_items().is_empty());
        assert!(read_uri_bytes("content://x", 10).is_err());
        assert!(set_clipboard_image_png(b"x", "x.png").is_err());
        assert!(!set_clipboard_uris(&["content://x".to_owned()], "l"));
    }
}
