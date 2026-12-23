//! Bilingual resources for clipboard sync, the clipboard card container and file offers.
//!
//! Pure `std` and self-contained apart from `super::Lang`. Format identifiers such as
//! `PNG`, `CF_DIB` and `CF_UNICODETEXT` stay untranslated; explanatory text is bilingual.

use super::Lang;

#[derive(Clone, Copy, Debug)]
pub struct ClipboardText {
    pub title: &'static str,
    pub text_clipboard: &'static str,
    pub image_clipboard: &'static str,
    pub file_list: &'static str,
    pub remote_files_title: &'static str,
    pub files_from_host: &'static str,
    pub download_to_phone: &'static str,
    pub cancel_download: &'static str,
    pub retry_pull: &'static str,
    pub pull_host_clipboard: &'static str,
    pub pull_remote_clipboard: &'static str,
    pub pull_now: &'static str,
    pub close: &'static str,
    pub dismiss_offer: &'static str,
    pub dismiss_short: &'static str,
    pub minimize_to_capsule: &'static str,
    pub expand_details: &'static str,
    pub view_details: &'static str,
    pub collapse_details: &'static str,
    pub cancel: &'static str,
    pub pulling: &'static str,
    pub pulled_to_clipboard: &'static str,
    pub pull_failed: &'static str,
    pub downloaded_to_phone: &'static str,
    pub download_complete: &'static str,
    pub download_failed: &'static str,
    pub file_saved: &'static str,
    pub preparing_download: &'static str,
    pub downloading_files: &'static str,
    pub pull_files_requested: &'static str,
    pub pull_failed_tap_retry: &'static str,
    pub download_done_tap_view: &'static str,
    pub download_failed_tap_retry: &'static str,
    pub clipboard_not_connected: &'static str,
    pub manual_sync: &'static str,
    pub text_image_sync: &'static str,
    pub auto_sync_text_image: &'static str,
    pub auto_sync_hint: &'static str,
    pub sync_file_list: &'static str,
    pub sync_clipboard_files: &'static str,
    pub sync_files_hint: &'static str,
    pub manual_pull_requires_session: &'static str,
    pub control_required: &'static str,
    pub host_files_unsupported: &'static str,
    pub view_only_no_write: &'static str,
    pub permission_restricted: &'static str,
    pub no_remote_clipboard_permission: &'static str,
    pub remote_clipboard_available: &'static str,
    pub foreground_sync_hint: &'static str,
    pub touch_paused_hint: &'static str,
    pub text_format_label: &'static str,
    pub image_format_label: &'static str,
    pub format_png: &'static str,
    pub format_cf_dib: &'static str,
    pub format_cf_unicodetext: &'static str,
    pub image_png_ready: &'static str,
    pub image_dib_ready: &'static str,
    pub image_received: &'static str,
    pub image_decode_failed: &'static str,
    pub err_empty_or_invalid_text: &'static str,
    pub err_session_closed_text: &'static str,
    pub err_download_state_unavailable: &'static str,
    pub err_list_files_failed: &'static str,
    pub err_remote_list_empty: &'static str,
    pub err_no_files_selected: &'static str,
    pub err_create_dest_dir: &'static str,
    pub err_unsafe_dir_path: &'static str,
    pub err_create_subdir: &'static str,
    pub err_session_closed_abort: &'static str,
    pub err_unsafe_file_path: &'static str,
    pub err_create_parent_dir: &'static str,
    pub err_incomplete_file: &'static str,
    pub err_rename_temp: &'static str,
    pub err_only_android: &'static str,
    pub err_android_not_ready: &'static str,
    pub err_uri_empty: &'static str,
    pub err_uri_parse: &'static str,
    pub err_open_file_stream: &'static str,
    pub err_file_too_large: &'static str,
    pub err_image_empty: &'static str,
    pub err_mediastore_unavailable: &'static str,
    pub err_mediastore_create: &'static str,
    pub err_write_image_stream: &'static str,
    pub err_create_image_clip: &'static str,
    pub err_create_file_clip: &'static str,
}

pub static CLIPBOARD_ZH: ClipboardText = ClipboardText {
    title: "剪贴板",
    text_clipboard: "文字剪贴板",
    image_clipboard: "图片剪贴板",
    file_list: "文件列表",
    remote_files_title: "远端剪贴板文件列表",
    files_from_host: "来自被控端的文件",
    download_to_phone: "下载到手机",
    cancel_download: "取消下载",
    retry_pull: "重试拉取",
    pull_host_clipboard: "拉取被控端剪贴板",
    pull_remote_clipboard: "拉取远端剪贴板",
    pull_now: "立即拉取被控端剪贴板",
    close: "关闭",
    dismiss_offer: "忽略本次文件列表",
    dismiss_short: "忽略",
    minimize_to_capsule: "最小化为进度胶囊",
    expand_details: "展开详情",
    view_details: "查看详情",
    collapse_details: "收起详情",
    cancel: "取消",
    pulling: "拉取中…",
    pulled_to_clipboard: "已拉取到剪贴板",
    pull_failed: "无法拉取剪贴板",
    downloaded_to_phone: "已下载到手机",
    download_complete: "下载完成",
    download_failed: "下载失败",
    file_saved: "文件已保存",
    preparing_download: "正在准备下载…",
    downloading_files: "正在下载剪贴板文件…",
    pull_files_requested: "正在从被控端拉取剪贴板文件…",
    pull_failed_tap_retry: "拉取剪贴板内容失败，点按重试",
    download_done_tap_view: "剪贴板文件下载完成，点按查看",
    download_failed_tap_retry: "剪贴板文件下载失败，点按重试",
    clipboard_not_connected: "剪贴板尚未连接，请稍后再试。",
    manual_sync: "手动同步剪贴板",
    text_image_sync: "文字与图片同步",
    auto_sync_text_image: "自动同步剪贴板（文字与图片）",
    auto_sync_hint: "关闭后仍可用下方按钮手动拉取被控端剪贴板",
    sync_file_list: "同步文件列表",
    sync_clipboard_files: "同步剪贴板文件列表",
    sync_files_hint: "需被控端协商 clipboard.files 并授予文件权限",
    manual_pull_requires_session: "连接会话后可手动拉取被控端剪贴板。",
    control_required: "需先获取控制权",
    host_files_unsupported: "被控端不支持剪贴板文件列表",
    view_only_no_write: "仅观看时不可写入远端剪贴板",
    permission_restricted: "剪贴板权限受限",
    no_remote_clipboard_permission: "无远端剪贴板权限",
    remote_clipboard_available: "远端剪贴板可用",
    foreground_sync_hint: "在另一应用复制后回到本应用即可同步",
    touch_paused_hint: "卡片显示时暂停向桌面发送触控；点关闭恢复。",
    text_format_label: "文本格式",
    image_format_label: "图片格式",
    format_png: "PNG",
    format_cf_dib: "CF_DIB",
    format_cf_unicodetext: "CF_UNICODETEXT",
    image_png_ready: "图片已就绪（PNG）",
    image_dib_ready: "图片已就绪（CF_DIB）",
    image_received: "已接收远端图片",
    image_decode_failed: "图片格式无法识别或解码失败",
    err_empty_or_invalid_text: "文本为空或包含无效字符",
    err_session_closed_text: "会话已断开，文字没有发送",
    err_download_state_unavailable: "下载状态不可用",
    err_list_files_failed: "读取文件列表失败",
    err_remote_list_empty: "远端文件列表为空",
    err_no_files_selected: "没有选中的文件",
    err_create_dest_dir: "无法创建目标目录",
    err_unsafe_dir_path: "不安全的目录路径",
    err_create_subdir: "无法创建子目录",
    err_session_closed_abort: "会话已关闭，下载已中止",
    err_unsafe_file_path: "不安全的文件路径",
    err_create_parent_dir: "无法创建父目录",
    err_incomplete_file: "文件内容不完整",
    err_rename_temp: "重命名临时文件失败",
    err_only_android: "仅 Android 支持",
    err_android_not_ready: "Android 运行环境尚未就绪",
    err_uri_empty: "Uri 为空",
    err_uri_parse: "Uri 解析失败",
    err_open_file_stream: "无法打开文件流（可能被拒绝或已删除）",
    err_file_too_large: "文件大小超过允许上限",
    err_image_empty: "图片数据为空",
    err_mediastore_unavailable: "MediaStore 图片集合不可用",
    err_mediastore_create: "MediaStore 创建图片失败",
    err_write_image_stream: "无法写入图片流",
    err_create_image_clip: "创建图片 ClipData 失败",
    err_create_file_clip: "创建文件 ClipData 失败",
};

pub static CLIPBOARD_EN: ClipboardText = ClipboardText {
    title: "Clipboard",
    text_clipboard: "Text clipboard",
    image_clipboard: "Image clipboard",
    file_list: "File list",
    remote_files_title: "Remote clipboard file list",
    files_from_host: "Files from host",
    download_to_phone: "Download to phone",
    cancel_download: "Cancel download",
    retry_pull: "Retry pull",
    pull_host_clipboard: "Pull host clipboard",
    pull_remote_clipboard: "Pull remote clipboard",
    pull_now: "Pull host clipboard now",
    close: "Close",
    dismiss_offer: "Dismiss this file list",
    dismiss_short: "Dismiss",
    minimize_to_capsule: "Minimize to progress capsule",
    expand_details: "Expand details",
    view_details: "View details",
    collapse_details: "Collapse details",
    cancel: "Cancel",
    pulling: "Pulling...",
    pulled_to_clipboard: "Pulled to clipboard",
    pull_failed: "Unable to pull clipboard",
    downloaded_to_phone: "Downloaded to phone",
    download_complete: "Download complete",
    download_failed: "Download failed",
    file_saved: "File saved",
    preparing_download: "Preparing download...",
    downloading_files: "Downloading clipboard files...",
    pull_files_requested: "Pulling clipboard files from host...",
    pull_failed_tap_retry: "Failed to pull clipboard content. Tap to retry.",
    download_done_tap_view: "Clipboard download complete. Tap to view.",
    download_failed_tap_retry: "Clipboard download failed. Tap to retry.",
    clipboard_not_connected: "Clipboard is not connected yet. Please try again shortly.",
    manual_sync: "Manual clipboard sync",
    text_image_sync: "Text and image sync",
    auto_sync_text_image: "Auto-sync clipboard (text and images)",
    auto_sync_hint: "When off, use the button below to pull from the host manually",
    sync_file_list: "Sync file list",
    sync_clipboard_files: "Sync clipboard file list",
    sync_files_hint: "Requires host clipboard.files support and file permission",
    manual_pull_requires_session: "Connect to a session to pull from the host clipboard manually.",
    control_required: "Control permission required first",
    host_files_unsupported: "Host does not support clipboard file lists",
    view_only_no_write: "Remote clipboard cannot be written in watch-only mode",
    permission_restricted: "Clipboard permission restricted",
    no_remote_clipboard_permission: "No remote clipboard permission",
    remote_clipboard_available: "Remote clipboard available",
    foreground_sync_hint: "Copy in another app, then return to this app to sync",
    touch_paused_hint: "Touch input to the desktop is paused while this card is open. Tap Close to resume.",
    text_format_label: "Text format",
    image_format_label: "Image format",
    format_png: "PNG",
    format_cf_dib: "CF_DIB",
    format_cf_unicodetext: "CF_UNICODETEXT",
    image_png_ready: "Image ready (PNG)",
    image_dib_ready: "Image ready (CF_DIB)",
    image_received: "Received image from host",
    image_decode_failed: "Unsupported or undecodable image format",
    err_empty_or_invalid_text: "Text is empty or contains invalid characters",
    err_session_closed_text: "Session disconnected. Text was not sent.",
    err_download_state_unavailable: "Download state unavailable",
    err_list_files_failed: "Failed to read file list",
    err_remote_list_empty: "Remote file list is empty",
    err_no_files_selected: "No files selected",
    err_create_dest_dir: "Cannot create destination folder",
    err_unsafe_dir_path: "Unsafe directory path",
    err_create_subdir: "Cannot create subfolder",
    err_session_closed_abort: "Session closed. Download aborted.",
    err_unsafe_file_path: "Unsafe file path",
    err_create_parent_dir: "Cannot create parent folder",
    err_incomplete_file: "File content is incomplete",
    err_rename_temp: "Failed to rename temporary file",
    err_only_android: "Only supported on Android",
    err_android_not_ready: "Android runtime is not ready yet",
    err_uri_empty: "Uri is empty",
    err_uri_parse: "Failed to parse Uri",
    err_open_file_stream: "Cannot open file stream (permission denied or deleted)",
    err_file_too_large: "File exceeds the size limit",
    err_image_empty: "Image data is empty",
    err_mediastore_unavailable: "MediaStore image collection unavailable",
    err_mediastore_create: "MediaStore failed to create image",
    err_write_image_stream: "Cannot write to image stream",
    err_create_image_clip: "Failed to create image ClipData",
    err_create_file_clip: "Failed to create file ClipData",
};

pub fn clipboard_t(lang: Lang) -> &'static ClipboardText {
    match lang {
        Lang::Zh => &CLIPBOARD_ZH,
        Lang::En => &CLIPBOARD_EN,
    }
}

pub fn fmt_progress(lang: Lang, done: usize, total: usize) -> String {
    if lang.is_zh() {
        format!("正在下载 {done} / {total}")
    } else {
        format!("Downloading {done} / {total}")
    }
}

pub fn fmt_percent(lang: Lang, pct: u32) -> String {
    if lang.is_zh() {
        format!("已下载 {pct}%")
    } else {
        format!("{pct}% downloaded")
    }
}

pub fn fmt_file_count(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("{n} 个文件")
    } else if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

pub fn fmt_download_files_progress(lang: Lang, done: usize, total: usize) -> String {
    if lang.is_zh() {
        format!("已下载 {done}/{total} 个文件")
    } else {
        format!("Downloaded {done}/{total} files")
    }
}

pub fn fmt_more_items(lang: Lang, rest: usize) -> String {
    if lang.is_zh() {
        format!("… 以及另外 {rest} 项")
    } else if rest == 1 {
        "1 more item".to_owned()
    } else {
        format!("{rest} more items")
    }
}

pub fn fmt_pull_requested(lang: Lang, count: usize) -> String {
    if lang.is_zh() {
        format!("已请求拉取远端剪贴板（{count} 种格式）")
    } else {
        format!("Requested remote clipboard pull ({count} formats)")
    }
}

pub fn fmt_offer_summary(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("被控端剪贴板含 {n} 项文件")
    } else {
        format!("Host clipboard offers {n} file(s)")
    }
}

pub fn fmt_download_failed(lang: Lang, error: &str) -> String {
    if lang.is_zh() {
        format!("下载失败：{error}")
    } else {
        format!("Download failed: {error}")
    }
}

pub fn fmt_download_saved_to(lang: Lang, path: &str) -> String {
    if lang.is_zh() {
        format!("剪贴板文件已下载到 {path}")
    } else {
        format!("Clipboard files downloaded to {path}")
    }
}

pub fn fmt_pull_failed_detail(lang: Lang, error: &str) -> String {
    if lang.is_zh() {
        format!("拉取远端剪贴板失败：{error}")
    } else {
        format!("Failed to pull remote clipboard: {error}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_tables_are_complete_and_english_is_ascii() {
        let zh = &CLIPBOARD_ZH;
        let en = &CLIPBOARD_EN;
        let pairs = [
            (zh.title, en.title),
            (zh.text_clipboard, en.text_clipboard),
            (zh.image_clipboard, en.image_clipboard),
            (zh.file_list, en.file_list),
            (zh.remote_files_title, en.remote_files_title),
            (zh.files_from_host, en.files_from_host),
            (zh.download_to_phone, en.download_to_phone),
            (zh.cancel_download, en.cancel_download),
            (zh.retry_pull, en.retry_pull),
            (zh.pull_host_clipboard, en.pull_host_clipboard),
            (zh.pull_remote_clipboard, en.pull_remote_clipboard),
            (zh.pull_now, en.pull_now),
            (zh.close, en.close),
            (zh.dismiss_offer, en.dismiss_offer),
            (zh.dismiss_short, en.dismiss_short),
            (zh.minimize_to_capsule, en.minimize_to_capsule),
            (zh.expand_details, en.expand_details),
            (zh.view_details, en.view_details),
            (zh.collapse_details, en.collapse_details),
            (zh.cancel, en.cancel),
            (zh.pulling, en.pulling),
            (zh.pulled_to_clipboard, en.pulled_to_clipboard),
            (zh.pull_failed, en.pull_failed),
            (zh.downloaded_to_phone, en.downloaded_to_phone),
            (zh.download_complete, en.download_complete),
            (zh.download_failed, en.download_failed),
            (zh.file_saved, en.file_saved),
            (zh.preparing_download, en.preparing_download),
            (zh.downloading_files, en.downloading_files),
            (zh.pull_files_requested, en.pull_files_requested),
            (zh.pull_failed_tap_retry, en.pull_failed_tap_retry),
            (zh.download_done_tap_view, en.download_done_tap_view),
            (zh.download_failed_tap_retry, en.download_failed_tap_retry),
            (zh.clipboard_not_connected, en.clipboard_not_connected),
            (zh.manual_sync, en.manual_sync),
            (zh.text_image_sync, en.text_image_sync),
            (zh.auto_sync_text_image, en.auto_sync_text_image),
            (zh.auto_sync_hint, en.auto_sync_hint),
            (zh.sync_file_list, en.sync_file_list),
            (zh.sync_clipboard_files, en.sync_clipboard_files),
            (zh.sync_files_hint, en.sync_files_hint),
            (
                zh.manual_pull_requires_session,
                en.manual_pull_requires_session,
            ),
            (zh.control_required, en.control_required),
            (zh.host_files_unsupported, en.host_files_unsupported),
            (zh.view_only_no_write, en.view_only_no_write),
            (zh.permission_restricted, en.permission_restricted),
            (
                zh.no_remote_clipboard_permission,
                en.no_remote_clipboard_permission,
            ),
            (zh.remote_clipboard_available, en.remote_clipboard_available),
            (zh.foreground_sync_hint, en.foreground_sync_hint),
            (zh.touch_paused_hint, en.touch_paused_hint),
            (zh.text_format_label, en.text_format_label),
            (zh.image_format_label, en.image_format_label),
            (zh.format_png, en.format_png),
            (zh.format_cf_dib, en.format_cf_dib),
            (zh.format_cf_unicodetext, en.format_cf_unicodetext),
            (zh.image_png_ready, en.image_png_ready),
            (zh.image_dib_ready, en.image_dib_ready),
            (zh.image_received, en.image_received),
            (zh.image_decode_failed, en.image_decode_failed),
            (zh.err_empty_or_invalid_text, en.err_empty_or_invalid_text),
            (zh.err_session_closed_text, en.err_session_closed_text),
            (
                zh.err_download_state_unavailable,
                en.err_download_state_unavailable,
            ),
            (zh.err_list_files_failed, en.err_list_files_failed),
            (zh.err_remote_list_empty, en.err_remote_list_empty),
            (zh.err_no_files_selected, en.err_no_files_selected),
            (zh.err_create_dest_dir, en.err_create_dest_dir),
            (zh.err_unsafe_dir_path, en.err_unsafe_dir_path),
            (zh.err_create_subdir, en.err_create_subdir),
            (zh.err_session_closed_abort, en.err_session_closed_abort),
            (zh.err_unsafe_file_path, en.err_unsafe_file_path),
            (zh.err_create_parent_dir, en.err_create_parent_dir),
            (zh.err_incomplete_file, en.err_incomplete_file),
            (zh.err_rename_temp, en.err_rename_temp),
            (zh.err_only_android, en.err_only_android),
            (zh.err_android_not_ready, en.err_android_not_ready),
            (zh.err_uri_empty, en.err_uri_empty),
            (zh.err_uri_parse, en.err_uri_parse),
            (zh.err_open_file_stream, en.err_open_file_stream),
            (zh.err_file_too_large, en.err_file_too_large),
            (zh.err_image_empty, en.err_image_empty),
            (zh.err_mediastore_unavailable, en.err_mediastore_unavailable),
            (zh.err_mediastore_create, en.err_mediastore_create),
            (zh.err_write_image_stream, en.err_write_image_stream),
            (zh.err_create_image_clip, en.err_create_image_clip),
            (zh.err_create_file_clip, en.err_create_file_clip),
        ];
        assert_eq!(pairs.len(), 85);
        for (index, (z, e)) in pairs.iter().enumerate() {
            assert!(!z.trim().is_empty(), "zh field #{index} is empty");
            assert!(e.is_ascii(), "en field #{index} is not pure ASCII: {e:?}");
        }
        assert_eq!(clipboard_t(Lang::Zh).title, CLIPBOARD_ZH.title);
        assert_eq!(clipboard_t(Lang::En).title, CLIPBOARD_EN.title);
        assert_eq!(CLIPBOARD_ZH.format_png, "PNG");
        assert_eq!(CLIPBOARD_EN.format_png, "PNG");
        assert_eq!(CLIPBOARD_ZH.format_cf_dib, "CF_DIB");
        assert_eq!(CLIPBOARD_EN.format_cf_dib, "CF_DIB");
    }

    #[test]
    fn all_fmt_functions_include_ascii_params_and_are_ascii_in_english() {
        let cases: [(String, String, &[&str]); 10] = [
            (
                fmt_progress(Lang::En, 2, 7),
                fmt_progress(Lang::Zh, 2, 7),
                &["2", "7"],
            ),
            (
                fmt_percent(Lang::En, 42),
                fmt_percent(Lang::Zh, 42),
                &["42"],
            ),
            (
                fmt_file_count(Lang::En, 3),
                fmt_file_count(Lang::Zh, 3),
                &["3"],
            ),
            (
                fmt_download_files_progress(Lang::En, 1, 4),
                fmt_download_files_progress(Lang::Zh, 1, 4),
                &["1", "4"],
            ),
            (
                fmt_more_items(Lang::En, 5),
                fmt_more_items(Lang::Zh, 5),
                &["5"],
            ),
            (
                fmt_pull_requested(Lang::En, 6),
                fmt_pull_requested(Lang::Zh, 6),
                &["6"],
            ),
            (
                fmt_offer_summary(Lang::En, 8),
                fmt_offer_summary(Lang::Zh, 8),
                &["8"],
            ),
            (
                fmt_download_failed(Lang::En, "E_IO"),
                fmt_download_failed(Lang::Zh, "E_IO"),
                &["E_IO"],
            ),
            (
                fmt_download_saved_to(Lang::En, "C:/Download/Clipboard"),
                fmt_download_saved_to(Lang::Zh, "C:/Download/Clipboard"),
                &["C:/Download/Clipboard"],
            ),
            (
                fmt_pull_failed_detail(Lang::En, "E_NET"),
                fmt_pull_failed_detail(Lang::Zh, "E_NET"),
                &["E_NET"],
            ),
        ];
        for (en, zh, needles) in cases {
            assert!(en.is_ascii(), "en fmt output not ASCII: {en}");
            assert!(!zh.trim().is_empty(), "zh fmt output is empty");
            for needle in needles {
                assert!(en.contains(needle), "en output {en:?} missing {needle:?}");
                assert!(zh.contains(needle), "zh output {zh:?} missing {needle:?}");
            }
        }

        assert_eq!(fmt_progress(Lang::Zh, 1, 3), "正在下载 1 / 3");
        assert_eq!(fmt_file_count(Lang::Zh, 1), "1 个文件");
        assert_eq!(fmt_file_count(Lang::En, 1), "1 file");
        assert_eq!(fmt_file_count(Lang::En, 0), "0 files");
        assert_eq!(fmt_file_count(Lang::En, 2), "2 files");
        assert_eq!(fmt_more_items(Lang::En, 1), "1 more item");
        assert_eq!(fmt_file_count(Lang::En, 9).as_str(), "9 files");
        assert!(fmt_file_count(Lang::En, 1).contains('1'));
    }
}
