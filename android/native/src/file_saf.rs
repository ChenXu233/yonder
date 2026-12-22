//! Android external-storage and MediaStore export helpers.

use std::path::{Path, PathBuf};

fn mime_for(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "txt" => "text/plain",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Default local browse root: app-specific external files dir, else internal files dir.
pub fn default_local_root() -> Option<PathBuf> {
    default_local_root_impl()
}

/// Whether MANAGE_EXTERNAL_STORAGE (all-files access) is granted, or not required.
pub fn is_all_files_access() -> bool {
    is_all_files_access_impl()
}

/// Open the system settings page that grants all-files access to this app.
pub fn open_all_files_settings() -> bool {
    open_all_files_settings_impl()
}

/// Export a local file into the public system Downloads/Yonder directory.
///
/// Returns a human-readable destination (relative Download/Yonder path on API 29+,
/// absolute path on API 28) or a Simplified Chinese error message.
pub fn export_to_downloads(local_file: &Path) -> Result<String, String> {
    export_to_downloads_impl(local_file)
}

#[cfg(target_os = "android")]
fn default_local_root_impl() -> Option<PathBuf> {
    use jni::objects::{JObject, JValue};
    use jni::refs::Reference as _;

    let (vm, activity_raw) = jvm_and_activity()?;
    vm.attach_current_thread(|env| -> jni::errors::Result<Option<PathBuf>> {
        // SAFETY: activity_raw is the unowned global Activity reference owned by
        // NativeActivity and kept for the process lifetime; only borrowed here.
        let activity = unsafe { JObject::from_raw(env, activity_raw) };
        let null_obj = JObject::null();
        let dir = match env.call_method(
            &activity,
            jni::jni_str!("getExternalFilesDir"),
            jni::jni_sig!("(Ljava/lang/String;)Ljava/io/File;"),
            &[JValue::Object(&null_obj)],
        ) {
            Ok(v) => match v.l() {
                Ok(d) if !d.is_null() => Some(d),
                _ => {
                    if env.exception_check() {
                        env.exception_clear();
                    }
                    None
                }
            },
            Err(_) => {
                if env.exception_check() {
                    env.exception_clear();
                }
                None
            }
        };
        let dir = match dir {
            Some(d) => d,
            None => {
                let d = env
                    .call_method(
                        &activity,
                        jni::jni_str!("getFilesDir"),
                        jni::jni_sig!("()Ljava/io/File;"),
                        &[],
                    )?
                    .l()?;
                if d.is_null() {
                    return Ok(None);
                }
                d
            }
        };
        let path = java_file_absolute_path(env, &dir)?;
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    })
    .ok()
    .flatten()
}

#[cfg(not(target_os = "android"))]
fn default_local_root_impl() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "android")]
fn is_all_files_access_impl() -> bool {
    let Some((vm, _)) = jvm_only() else {
        return false;
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let result = (|| -> jni::errors::Result<bool> {
            let sdk = sdk_int(env)?;
            if sdk < 30 {
                return Ok(true);
            }
            env.call_static_method(
                jni::jni_str!("android/os/Environment"),
                jni::jni_str!("isExternalStorageManager"),
                jni::jni_sig!("()Z"),
                &[],
            )?
            .z()
        })();
        if result.is_err() && env.exception_check() {
            env.exception_clear();
        }
        Ok(result.unwrap_or(false))
    })
    .unwrap_or(false)
}

#[cfg(not(target_os = "android"))]
fn is_all_files_access_impl() -> bool {
    true
}

#[cfg(target_os = "android")]
fn open_all_files_settings_impl() -> bool {
    use jni::objects::{JObject, JString, JValue};
    use jni::refs::Reference as _;

    let Some((vm, activity_raw)) = jvm_and_activity() else {
        return false;
    };
    vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let result = (|| -> jni::errors::Result<bool> {
            // SAFETY: borrowed unowned global Activity reference from NativeActivity.
            let activity = unsafe { JObject::from_raw(env, activity_raw) };
            let sdk = sdk_int(env)?;
            let action = if sdk >= 30 {
                "android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION"
            } else {
                "android.settings.MANAGE_ALL_FILES_ACCESS_PERMISSION"
            };
            let pkg_obj = env
                .call_method(
                    &activity,
                    jni::jni_str!("getPackageName"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if pkg_obj.is_null() {
                return Ok(false);
            }
            let pkg_jstr = env.cast_local::<JString>(pkg_obj)?;
            let pkg = pkg_jstr.try_to_string(env)?;
            let uri_text = env.new_string(format!("package:{pkg}"))?;
            let uri = env
                .call_static_method(
                    jni::jni_str!("android/net/Uri"),
                    jni::jni_str!("parse"),
                    jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                    &[JValue::Object(&uri_text)],
                )?
                .l()?;
            if uri.is_null() {
                return Ok(false);
            }
            let action_str = env.new_string(action)?;
            let intent = env.new_object(
                jni::jni_str!("android/content/Intent"),
                jni::jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
                &[JValue::Object(&action_str), JValue::Object(&uri)],
            )?;
            env.call_method(
                &activity,
                jni::jni_str!("startActivity"),
                jni::jni_sig!("(Landroid/content/Intent;)V"),
                &[JValue::Object(&intent)],
            )?;
            Ok(true)
        })();
        if result.is_err() && env.exception_check() {
            env.exception_clear();
        }
        Ok(result.unwrap_or(false))
    })
    .unwrap_or(false)
}

#[cfg(not(target_os = "android"))]
fn open_all_files_settings_impl() -> bool {
    false
}

#[cfg(target_os = "android")]
fn export_to_downloads_impl(local_file: &Path) -> Result<String, String> {
    use jni::objects::{JObject, JValue};
    use jni::refs::Reference as _;
    use std::io::Read as _;

    if !local_file.is_file() {
        return Err("要导出的本地文件不存在".to_owned());
    }
    let file_name = local_file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "无法获取文件名".to_owned())?;

    let Some((vm, activity_raw)) = jvm_and_activity() else {
        return Err("Android 运行环境尚未就绪，无法导出".to_owned());
    };
    let outcome = vm.attach_current_thread(|env| -> jni::errors::Result<Result<String, String>> {
        // SAFETY: borrowed unowned global Activity reference from NativeActivity.
        let activity = unsafe { JObject::from_raw(env, activity_raw) };
        let sdk = match sdk_int(env) {
            Ok(v) => v,
            Err(e) => {
                env.exception_clear();
                return Ok(Err(format!("读取系统版本失败：{e}")));
            }
        };
        if sdk < 29 {
            // API 28 legacy shared storage fallback.
            let dir = PathBuf::from("/sdcard/Download/Yonder");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return Ok(Err(format!("无法创建 Download/Yonder 目录：{e}")));
            }
            let target = dir.join(&file_name);
            return Ok(match std::fs::copy(local_file, &target) {
                Ok(_) => Ok(target.to_string_lossy().into_owned()),
                Err(e) => Err(format!("复制到系统下载目录失败：{e}")),
            });
        }

        let resolver = match env
            .call_method(
                &activity,
                jni::jni_str!("getContentResolver"),
                jni::jni_sig!("()Landroid/content/ContentResolver;"),
                &[],
            )
            .and_then(|v| v.l())
        {
            Ok(r) if !r.is_null() => r,
            _ => {
                env.exception_clear();
                return Ok(Err("无法获取系统内容解析器".to_owned()));
            }
        };

        let collection = match env
            .get_static_field(
                jni::jni_str!("android/media/MediaStore$Downloads"),
                jni::jni_str!("EXTERNAL_CONTENT_URI"),
                jni::jni_sig!("Landroid/net/Uri;"),
            )
            .and_then(|v| v.l())
        {
            Ok(u) if !u.is_null() => u,
            _ => {
                env.exception_clear();
                let fallback_text = match env.new_string("content://media/external/downloads") {
                    Ok(s) => s,
                    Err(e) => return Ok(Err(format!("构造下载目录地址失败：{e}"))),
                };
                match env.call_static_method(
                    jni::jni_str!("android/net/Uri"),
                    jni::jni_str!("parse"),
                    jni::jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                    &[JValue::Object(&fallback_text)],
                ) {
                    Ok(v) => match v.l() {
                        Ok(u) if !u.is_null() => u,
                        _ => {
                            env.exception_clear();
                            return Ok(Err("无法定位系统下载目录".to_owned()));
                        }
                    },
                    Err(e) => {
                        env.exception_clear();
                        return Ok(Err(format!("解析下载目录地址失败：{e}")));
                    }
                }
            }
        };

        let values = match env.new_object(
            jni::jni_str!("android/content/ContentValues"),
            jni::jni_sig!("()V"),
            &[],
        ) {
            Ok(v) => v,
            Err(e) => {
                env.exception_clear();
                return Ok(Err(format!("创建文件信息失败：{e}")));
            }
        };
        let mime = mime_for(local_file);
        let puts = [
            ("display_name", file_name.as_str()),
            ("mime_type", mime),
            ("relative_path", "Download/Yonder"),
        ];
        for (key, value) in puts {
            let k = match env.new_string(key) {
                Ok(s) => s,
                Err(e) => {
                    env.exception_clear();
                    return Ok(Err(format!("写入文件信息失败：{e}")));
                }
            };
            let v = match env.new_string(value) {
                Ok(s) => s,
                Err(e) => {
                    env.exception_clear();
                    return Ok(Err(format!("写入文件信息失败：{e}")));
                }
            };
            if let Err(e) = env.call_method(
                &values,
                jni::jni_str!("put"),
                jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&k), JValue::Object(&v)],
            ) {
                env.exception_clear();
                return Ok(Err(format!("填写文件信息失败：{e}")));
            }
        }

        let uri = match env
            .call_method(
                &resolver,
                jni::jni_str!("insert"),
                jni::jni_sig!(
                    "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;"
                ),
                &[JValue::Object(&collection), JValue::Object(&values)],
            )
            .and_then(|v| v.l())
        {
            Ok(u) if !u.is_null() => u,
            _ => {
                env.exception_clear();
                return Ok(Err("在系统下载目录中创建文件被拒绝".to_owned()));
            }
        };

        let write_inner = |env: &mut jni::Env<'_>,
                           resolver: &JObject<'_>,
                           uri: &JObject<'_>,
                           file_name: &str|
         -> Result<String, String> {
            let stream = match env
                .call_method(
                    resolver,
                    jni::jni_str!("openOutputStream"),
                    jni::jni_sig!("(Landroid/net/Uri;)Ljava/io/OutputStream;"),
                    &[JValue::Object(uri)],
                )
                .and_then(|v| v.l())
            {
                Ok(s) if !s.is_null() => s,
                _ => {
                    env.exception_clear();
                    return Err("无法打开下载文件的输出流".to_owned());
                }
            };
            let write_result: Result<(), String> = (|| -> Result<(), String> {
                let mut file = std::fs::File::open(local_file)
                    .map_err(|e| format!("打开本地文件失败：{e}"))?;
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = file
                        .read(&mut buf)
                        .map_err(|e| format!("读取本地文件失败：{e}"))?;
                    if n == 0 {
                        break;
                    }
                    let arr = env
                        .byte_array_from_slice(&buf[..n])
                        .map_err(|e| format!("分配传输缓冲区失败：{e}"))?;
                    env.call_method(
                        &stream,
                        jni::jni_str!("write"),
                        jni::jni_sig!("([B)V"),
                        &[JValue::Object(&arr)],
                    )
                    .map_err(|e| format!("写入系统下载目录失败：{e}"))?;
                }
                env.call_method(&stream, jni::jni_str!("flush"), jni::jni_sig!("()V"), &[])
                    .map_err(|e| format!("刷新下载文件失败：{e}"))?;
                Ok(())
            })();
            let close_res =
                env.call_method(&stream, jni::jni_str!("close"), jni::jni_sig!("()V"), &[]);
            if env.exception_check() {
                env.exception_clear();
            }
            if let Err(e) = write_result {
                return Err(e);
            }
            if let Err(e) = close_res {
                return Err(format!("关闭下载文件失败：{e}"));
            }
            Ok(format!("Download/Yonder/{file_name}"))
        };

        match write_inner(env, &resolver, &uri, &file_name) {
            Ok(dest) => Ok(Ok(dest)),
            Err(err) => {
                // Remove the incomplete MediaStore row so a failed export leaves no orphan.
                env.exception_clear();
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
                env.exception_clear();
                Ok(Err(err))
            }
        }
    });
    match outcome {
        Ok(inner) => inner,
        Err(e) => Err(format!("导出到下载目录失败：{e}")),
    }
}

#[cfg(not(target_os = "android"))]
fn export_to_downloads_impl(local_file: &Path) -> Result<String, String> {
    if !local_file.is_file() {
        Err("要导出的本地文件不存在".to_owned())
    } else {
        Err("导出到系统下载目录仅支持 Android 设备".to_owned())
    }
}

#[cfg(target_os = "android")]
fn jvm_only() -> Option<(jni::vm::JavaVM, *mut jni::sys::_jobject)> {
    let native = crate::intent::installed();
    if native.vm.is_null() {
        return None;
    }
    let vm_ptr = native.vm.cast::<jni::sys::JavaVM>();
    // SAFETY: vm_ptr is the live JavaVM pointer supplied by AndroidApp.
    let vm = unsafe { jni::vm::JavaVM::from_raw(vm_ptr) };
    Some((vm, std::ptr::null_mut()))
}

#[cfg(target_os = "android")]
fn jvm_and_activity() -> Option<(jni::vm::JavaVM, *mut jni::sys::_jobject)> {
    let native = crate::intent::installed();
    if native.vm.is_null() || native.activity.is_null() {
        return None;
    }
    let vm_ptr = native.vm.cast::<jni::sys::JavaVM>();
    let activity_ptr = native.activity.cast::<jni::sys::_jobject>();
    // SAFETY: vm_ptr is the live JavaVM pointer supplied by AndroidApp.
    let vm = unsafe { jni::vm::JavaVM::from_raw(vm_ptr) };
    Some((vm, activity_ptr))
}

#[cfg(target_os = "android")]
fn sdk_int(env: &mut jni::Env<'_>) -> jni::errors::Result<i32> {
    env.get_static_field(
        jni::jni_str!("android/os/Build$VERSION"),
        jni::jni_str!("SDK_INT"),
        jni::jni_sig!("I"),
    )?
    .i()
}

#[cfg(target_os = "android")]
fn java_file_absolute_path(
    env: &mut jni::Env<'_>,
    file: &jni::objects::JObject<'_>,
) -> jni::errors::Result<String> {
    use jni::objects::JString;
    let p = env
        .call_method(
            file,
            jni::jni_str!("getAbsolutePath"),
            jni::jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    if p.is_null() {
        return Ok(String::new());
    }
    let s = env.cast_local::<JString>(p)?;
    s.try_to_string(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_types_cover_common_extensions() {
        assert_eq!(mime_for(Path::new("a.png")), "image/png");
        assert_eq!(mime_for(Path::new("a.JPG")), "image/jpeg");
        assert_eq!(mime_for(Path::new("a.mp4")), "video/mp4");
        assert_eq!(mime_for(Path::new("a.txt")), "text/plain");
        assert_eq!(mime_for(Path::new("a.bin")), "application/octet-stream");
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn non_android_stubs_return_safe_defaults() {
        assert!(default_local_root().is_none());
        assert!(is_all_files_access());
        assert!(!open_all_files_settings());
        assert!(export_to_downloads(Path::new("/nonexistent/file.txt")).is_err());
    }
}
