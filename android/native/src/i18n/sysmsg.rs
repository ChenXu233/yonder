//! Bilingual resources for system notices, deep-link prompts, shared labels and keyboard bridge status.
//!
//! Pure `std` and self-contained apart from `super::Lang`. Deep-link callers map their
//! routing outcome to `LinkNoticeKind` instead of branching on rendered strings.

use super::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkNoticeKind {
    Malformed,
    DeviceNotFound,
    EmptyDeviceId,
    OfflineDeferred,
    SwitchConfirmNeeded,
}

impl LinkNoticeKind {
    pub const ALL: [LinkNoticeKind; 5] = [
        LinkNoticeKind::Malformed,
        LinkNoticeKind::DeviceNotFound,
        LinkNoticeKind::EmptyDeviceId,
        LinkNoticeKind::OfflineDeferred,
        LinkNoticeKind::SwitchConfirmNeeded,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevelKind {
    Info,
    Warning,
    Error,
}

impl NoticeLevelKind {
    pub const ALL: [NoticeLevelKind; 3] = [
        NoticeLevelKind::Info,
        NoticeLevelKind::Warning,
        NoticeLevelKind::Error,
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct SysText {
    pub switch_confirm_ok: &'static str,
    pub switch_confirm_cancel: &'static str,
    pub switch_confirm_title: &'static str,
    pub detail_label: &'static str,
    pub collapse_label: &'static str,
    pub dismiss_label: &'static str,
    pub go_settings_label: &'static str,
    pub retry_label: &'static str,
    pub ok_label: &'static str,
    pub cancel_label: &'static str,
    pub close_label: &'static str,
    pub confirm_label: &'static str,
    pub copy_label: &'static str,
    pub open_label: &'static str,
    pub view_label: &'static str,
    pub level_info: &'static str,
    pub level_warning: &'static str,
    pub level_error: &'static str,
    pub link_malformed_title: &'static str,
    pub link_malformed_body: &'static str,
    pub link_not_found_title: &'static str,
    pub link_not_found_body: &'static str,
    pub link_empty_id_title: &'static str,
    pub link_empty_id_body: &'static str,
    pub link_offline_title: &'static str,
    pub link_offline_body: &'static str,
    pub link_switch_title: &'static str,
    pub link_switch_body: &'static str,
    pub send_failed_retry: &'static str,
    pub input_send_failed: &'static str,
    pub preparing_input: &'static str,
    pub keyboard_connected: &'static str,
    pub keyboard_disconnected: &'static str,
    pub draft_empty: &'static str,
    pub draft_too_long: &'static str,
    pub draft_control_char: &'static str,
    pub input_panel_open: &'static str,
    pub not_holding_control: &'static str,
    pub queue_full: &'static str,
    pub paste_clipboard_unavailable: &'static str,
    pub paste_offer_failed: &'static str,
    pub paste_timeout: &'static str,
    pub composing_wait: &'static str,
    pub long_text_clipboard_warning: &'static str,
    pub segment_idle_hint: &'static str,
    pub direct_idle_hint: &'static str,
    pub prefs_save_failed_retry: &'static str,
    pub notification_permission_hint: &'static str,
    pub link_copied: &'static str,
    pub clipboard_write_failed: &'static str,
    pub storage_permission_hint: &'static str,
    pub storage_settings_open_failed: &'static str,
    pub transport_recovering: &'static str,
    pub connection_state_changed: &'static str,
}

pub static SYS_ZH: SysText = SysText {
    switch_confirm_ok: "确认切换",
    switch_confirm_cancel: "取消",
    switch_confirm_title: "切换到另一台设备？",
    detail_label: "详情",
    collapse_label: "收起",
    dismiss_label: "忽略",
    go_settings_label: "去系统设置",
    retry_label: "重试",
    ok_label: "确定",
    cancel_label: "取消",
    close_label: "关闭",
    confirm_label: "确认",
    copy_label: "复制",
    open_label: "打开",
    view_label: "查看",
    level_info: "提示",
    level_warning: "警告",
    level_error: "错误",
    link_malformed_title: "链接无法使用",
    link_malformed_body: "链接无效或参数格式不正确，请检查后重试。",
    link_not_found_title: "未找到目标设备",
    link_not_found_body: "这台设备不在当前账号的设备列表中，请确认设备 ID 或刷新列表。",
    link_empty_id_title: "链接缺少设备 ID",
    link_empty_id_body: "链接没有指定要打开的设备，请使用完整的设备链接。",
    link_offline_title: "已暂存链接，稍后继续",
    link_offline_body: "当前未连接服务器或设备列表尚未就绪，连接恢复后会自动继续。",
    link_switch_title: "切换到另一台设备？",
    link_switch_body: "已有一个远控会话正在进行，切换设备将断开当前会话；进行中的文件传输会中断。",
    send_failed_retry: "发送失败，点按重试",
    input_send_failed: "输入发送失败，请检查连接后重试",
    preparing_input: "正在准备输入…",
    keyboard_connected: "已连接到远端键盘",
    keyboard_disconnected: "远端键盘未连接",
    draft_empty: "草稿为空，未发送",
    draft_too_long: "草稿超过 4096 个 UTF-16 码元上限",
    draft_control_char: "文字含换行或控制字符，请改用远端回车/退格键",
    input_panel_open: "输入面板已打开，远端键盘输入已暂停",
    not_holding_control: "没有键鼠控制权，文字未发送",
    queue_full: "发送队列已满，请稍候再试",
    paste_clipboard_unavailable: "中文/非 ASCII 文本需要远端剪贴板权限，未发送后续按键",
    paste_offer_failed: "剪贴板提交失败，后续按键已取消",
    paste_timeout: "剪贴板粘贴超时，后续按键已取消",
    composing_wait: "请先让输入法上屏候选文字，再整段发送",
    long_text_clipboard_warning: "中文或非 ASCII 文本将覆盖远端剪贴板",
    segment_idle_hint: "纯 ASCII 按键直发不占剪贴板；非 ASCII 走剪贴板将覆盖远端剪贴板",
    direct_idle_hint: "组字上屏后发送；关闭键盘不发送草稿",
    prefs_save_failed_retry: "偏好设置保存失败，点按重试保存",
    notification_permission_hint: "通知权限未开启，不影响传输，可点按开启完成提醒",
    link_copied: "链接已复制。",
    clipboard_write_failed: "无法写入系统剪贴板，请重试。",
    storage_permission_hint: "授权完成后请返回本应用查看效果。",
    storage_settings_open_failed: "无法打开系统所有文件权限设置，请在系统设置中手动授予。",
    transport_recovering: "连接传输出现异常，正在尝试恢复",
    connection_state_changed: "连接状态发生变化，请留意当前会话状态",
};

pub static SYS_EN: SysText = SysText {
    switch_confirm_ok: "Switch",
    switch_confirm_cancel: "Cancel",
    switch_confirm_title: "Switch to another device?",
    detail_label: "Details",
    collapse_label: "Collapse",
    dismiss_label: "Dismiss",
    go_settings_label: "Open settings",
    retry_label: "Retry",
    ok_label: "OK",
    cancel_label: "Cancel",
    close_label: "Close",
    confirm_label: "Confirm",
    copy_label: "Copy",
    open_label: "Open",
    view_label: "View",
    level_info: "Info",
    level_warning: "Warning",
    level_error: "Error",
    link_malformed_title: "Link unavailable",
    link_malformed_body: "The link is invalid or has invalid parameters. Check it and try again.",
    link_not_found_title: "Device not found",
    link_not_found_body: "This device is not in the current account's device list. Check the device ID or refresh the list.",
    link_empty_id_title: "Missing device ID",
    link_empty_id_body: "The link does not name a device. Use a link with a device ID.",
    link_offline_title: "Link saved for later",
    link_offline_body: "Server is offline or the device list is not ready yet. The link will continue once connected.",
    link_switch_title: "Switch to another device?",
    link_switch_body: "A remote session is already active. Switching devices disconnects it and interrupts active file transfers.",
    send_failed_retry: "Send failed. Tap to retry",
    input_send_failed: "Failed to send input. Check the connection and try again.",
    preparing_input: "Preparing input...",
    keyboard_connected: "Connected to remote keyboard",
    keyboard_disconnected: "Remote keyboard disconnected",
    draft_empty: "Draft is empty; nothing was sent",
    draft_too_long: "Draft exceeds the 4096 UTF-16 code-unit limit",
    draft_control_char: "Text has newline or control characters; use remote Enter or Backspace",
    input_panel_open: "Input panel is open. Remote keyboard input is paused.",
    not_holding_control: "No keyboard or mouse control. Text was not sent.",
    queue_full: "Send queue is full. Try again shortly.",
    paste_clipboard_unavailable: "Non-ASCII text needs remote clipboard permission. Remaining keys were not sent.",
    paste_offer_failed: "Clipboard offer failed. Remaining keys were cancelled.",
    paste_timeout: "Clipboard paste timed out. Remaining keys were cancelled.",
    composing_wait: "Finish keyboard composing before sending",
    long_text_clipboard_warning: "Chinese or non-ASCII text will overwrite the remote clipboard",
    segment_idle_hint: "Printable ASCII uses HID keys; non-ASCII uses clipboard and overwrites the remote clipboard",
    direct_idle_hint: "Sent on commit; closing the keyboard never sends drafts",
    prefs_save_failed_retry: "Failed to save preferences. Tap to retry saving.",
    notification_permission_hint: "Notifications are off. Transfers still work; tap to enable completion alerts.",
    link_copied: "Link copied.",
    clipboard_write_failed: "Could not write to the system clipboard. Please try again.",
    storage_permission_hint: "Return to this app after granting permission to see the effect.",
    storage_settings_open_failed: "Could not open all-files settings. Grant access manually in system settings.",
    transport_recovering: "Transport error detected. Attempting to recover.",
    connection_state_changed: "Connection state changed. Check the current session status.",
};

pub fn sys_t(lang: Lang) -> &'static SysText {
    match lang {
        Lang::Zh => &SYS_ZH,
        Lang::En => &SYS_EN,
    }
}

pub fn link_notice_title(lang: Lang, kind: LinkNoticeKind) -> &'static str {
    let s = sys_t(lang);
    match kind {
        LinkNoticeKind::Malformed => s.link_malformed_title,
        LinkNoticeKind::DeviceNotFound => s.link_not_found_title,
        LinkNoticeKind::EmptyDeviceId => s.link_empty_id_title,
        LinkNoticeKind::OfflineDeferred => s.link_offline_title,
        LinkNoticeKind::SwitchConfirmNeeded => s.link_switch_title,
    }
}

pub fn link_notice_body(lang: Lang, kind: LinkNoticeKind) -> &'static str {
    let s = sys_t(lang);
    match kind {
        LinkNoticeKind::Malformed => s.link_malformed_body,
        LinkNoticeKind::DeviceNotFound => s.link_not_found_body,
        LinkNoticeKind::EmptyDeviceId => s.link_empty_id_body,
        LinkNoticeKind::OfflineDeferred => s.link_offline_body,
        LinkNoticeKind::SwitchConfirmNeeded => s.link_switch_body,
    }
}

pub fn fmt_switch_confirm_body(lang: Lang, device_id: &str) -> String {
    if lang.is_zh() {
        format!(
            "已有一个远控会话正在进行，切换到设备 {device_id} 将断开会话；文件传输会中断，确认后继续"
        )
    } else {
        format!(
            "A remote session is already active. Switching to device {device_id} will disconnect it and interrupt file transfers. Continue?"
        )
    }
}

pub fn level_label(lang: Lang, level: NoticeLevelKind) -> &'static str {
    let s = sys_t(lang);
    match level {
        NoticeLevelKind::Info => s.level_info,
        NoticeLevelKind::Warning => s.level_warning,
        NoticeLevelKind::Error => s.level_error,
    }
}

pub fn detail_label(lang: Lang) -> &'static str {
    sys_t(lang).detail_label
}

pub fn collapse_label(lang: Lang) -> &'static str {
    sys_t(lang).collapse_label
}

pub fn dismiss_label(lang: Lang) -> &'static str {
    sys_t(lang).dismiss_label
}

pub fn go_settings_label(lang: Lang) -> &'static str {
    sys_t(lang).go_settings_label
}

pub fn retry_label(lang: Lang) -> &'static str {
    sys_t(lang).retry_label
}

pub fn switch_confirm_ok(lang: Lang) -> &'static str {
    sys_t(lang).switch_confirm_ok
}

pub fn switch_confirm_cancel(lang: Lang) -> &'static str {
    sys_t(lang).switch_confirm_cancel
}

/// Formats unix seconds as `YYYY-MM-DD HH:MM` in UTC with pure integer math.
pub fn format_unix_minutes_utc(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);

    // Howard Hinnant's civil-from-days algorithm (proleptic Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

pub fn fmt_item_count(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("{n} 项")
    } else if n == 1 {
        "1 item".to_owned()
    } else {
        format!("{n} items")
    }
}

pub fn fmt_sending_items(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("发送中 {n} 项")
    } else {
        format!("Sending {n} item(s)")
    }
}

pub fn fmt_sending_with_notice(lang: Lang, n: usize, notice: &str) -> String {
    if lang.is_zh() {
        format!("发送中 {n} 项 · {notice}")
    } else {
        format!("Sending {n} item(s) - {notice}")
    }
}

pub fn fmt_send_failed(lang: Lang, reason: &str) -> String {
    if lang.is_zh() {
        format!("发送失败：{reason}")
    } else {
        format!("Send failed: {reason}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_tables_are_complete_and_english_is_ascii() {
        let zh = &SYS_ZH;
        let en = &SYS_EN;
        let pairs = [
            (zh.switch_confirm_ok, en.switch_confirm_ok),
            (zh.switch_confirm_cancel, en.switch_confirm_cancel),
            (zh.switch_confirm_title, en.switch_confirm_title),
            (zh.detail_label, en.detail_label),
            (zh.collapse_label, en.collapse_label),
            (zh.dismiss_label, en.dismiss_label),
            (zh.go_settings_label, en.go_settings_label),
            (zh.retry_label, en.retry_label),
            (zh.ok_label, en.ok_label),
            (zh.cancel_label, en.cancel_label),
            (zh.close_label, en.close_label),
            (zh.confirm_label, en.confirm_label),
            (zh.copy_label, en.copy_label),
            (zh.open_label, en.open_label),
            (zh.view_label, en.view_label),
            (zh.level_info, en.level_info),
            (zh.level_warning, en.level_warning),
            (zh.level_error, en.level_error),
            (zh.link_malformed_title, en.link_malformed_title),
            (zh.link_malformed_body, en.link_malformed_body),
            (zh.link_not_found_title, en.link_not_found_title),
            (zh.link_not_found_body, en.link_not_found_body),
            (zh.link_empty_id_title, en.link_empty_id_title),
            (zh.link_empty_id_body, en.link_empty_id_body),
            (zh.link_offline_title, en.link_offline_title),
            (zh.link_offline_body, en.link_offline_body),
            (zh.link_switch_title, en.link_switch_title),
            (zh.link_switch_body, en.link_switch_body),
            (zh.send_failed_retry, en.send_failed_retry),
            (zh.input_send_failed, en.input_send_failed),
            (zh.preparing_input, en.preparing_input),
            (zh.keyboard_connected, en.keyboard_connected),
            (zh.keyboard_disconnected, en.keyboard_disconnected),
            (zh.draft_empty, en.draft_empty),
            (zh.draft_too_long, en.draft_too_long),
            (zh.draft_control_char, en.draft_control_char),
            (zh.input_panel_open, en.input_panel_open),
            (zh.not_holding_control, en.not_holding_control),
            (zh.queue_full, en.queue_full),
            (
                zh.paste_clipboard_unavailable,
                en.paste_clipboard_unavailable,
            ),
            (zh.paste_offer_failed, en.paste_offer_failed),
            (zh.paste_timeout, en.paste_timeout),
            (zh.composing_wait, en.composing_wait),
            (
                zh.long_text_clipboard_warning,
                en.long_text_clipboard_warning,
            ),
            (zh.segment_idle_hint, en.segment_idle_hint),
            (zh.direct_idle_hint, en.direct_idle_hint),
            (zh.prefs_save_failed_retry, en.prefs_save_failed_retry),
            (
                zh.notification_permission_hint,
                en.notification_permission_hint,
            ),
            (zh.link_copied, en.link_copied),
            (zh.clipboard_write_failed, en.clipboard_write_failed),
            (zh.storage_permission_hint, en.storage_permission_hint),
            (
                zh.storage_settings_open_failed,
                en.storage_settings_open_failed,
            ),
            (zh.transport_recovering, en.transport_recovering),
            (zh.connection_state_changed, en.connection_state_changed),
        ];
        assert_eq!(pairs.len(), 54);
        for (index, (z, e)) in pairs.iter().enumerate() {
            assert!(!z.trim().is_empty(), "zh field #{index} is empty");
            assert!(e.is_ascii(), "en field #{index} is not pure ASCII: {e:?}");
        }
        assert_eq!(sys_t(Lang::Zh).detail_label, SYS_ZH.detail_label);
        assert_eq!(sys_t(Lang::En).detail_label, SYS_EN.detail_label);
    }

    #[test]
    fn link_notice_kind_covers_all_five_variants_in_both_languages() {
        assert_eq!(LinkNoticeKind::ALL.len(), 5);
        for kind in LinkNoticeKind::ALL {
            let zt = link_notice_title(Lang::Zh, kind);
            let zb = link_notice_body(Lang::Zh, kind);
            let et = link_notice_title(Lang::En, kind);
            let eb = link_notice_body(Lang::En, kind);
            assert!(
                !zt.is_empty() && !zb.is_empty(),
                "zh link notice missing for {kind:?}"
            );
            assert!(
                !et.is_empty() && !eb.is_empty(),
                "en link notice missing for {kind:?}"
            );
            assert!(et.is_ascii(), "en link title not ASCII: {et}");
            assert!(eb.is_ascii(), "en link body not ASCII: {eb}");
        }
        assert_eq!(
            link_notice_title(Lang::Zh, LinkNoticeKind::Malformed),
            "链接无法使用"
        );
        assert_eq!(
            link_notice_title(Lang::En, LinkNoticeKind::DeviceNotFound),
            "Device not found"
        );
    }

    #[test]
    fn level_enum_and_label_helpers_match_tables() {
        assert_eq!(NoticeLevelKind::ALL.len(), 3);
        for level in NoticeLevelKind::ALL {
            assert!(!level_label(Lang::Zh, level).is_empty());
            let en = level_label(Lang::En, level);
            assert!(en.is_ascii() && !en.is_empty(), "bad level label: {en}");
        }
        assert_eq!(detail_label(Lang::Zh), "详情");
        assert_eq!(detail_label(Lang::En), "Details");
        assert_eq!(collapse_label(Lang::En), "Collapse");
        assert_eq!(dismiss_label(Lang::En), "Dismiss");
        assert_eq!(go_settings_label(Lang::Zh), "去系统设置");
        assert_eq!(go_settings_label(Lang::En), "Open settings");
        assert_eq!(retry_label(Lang::En), "Retry");
        assert_eq!(switch_confirm_ok(Lang::Zh), SYS_ZH.switch_confirm_ok);
        assert_eq!(switch_confirm_cancel(Lang::En), "Cancel");
    }

    #[test]
    fn format_unix_minutes_utc_matches_known_utc_timestamps() {
        assert_eq!(format_unix_minutes_utc(0), "1970-01-01 00:00");
        assert_eq!(format_unix_minutes_utc(1_700_000_000), "2023-11-14 22:13");
        assert_eq!(format_unix_minutes_utc(-1), "1969-12-31 23:59");
        assert_eq!(format_unix_minutes_utc(1_700_000_060), "2023-11-14 22:14");
        assert!(format_unix_minutes_utc(0).is_ascii());
    }

    #[test]
    fn all_fmt_functions_include_ascii_params_and_are_ascii_in_english() {
        let cases: [(String, String, &[&str]); 6] = [
            (
                fmt_switch_confirm_body(Lang::En, "abc123dev"),
                fmt_switch_confirm_body(Lang::Zh, "abc123dev"),
                &["abc123dev"],
            ),
            (
                fmt_item_count(Lang::En, 7),
                fmt_item_count(Lang::Zh, 7),
                &["7"],
            ),
            (
                fmt_sending_items(Lang::En, 4),
                fmt_sending_items(Lang::Zh, 4),
                &["4"],
            ),
            (
                fmt_sending_with_notice(Lang::En, 3, "queued"),
                fmt_sending_with_notice(Lang::Zh, 3, "queued"),
                &["3", "queued"],
            ),
            (
                fmt_send_failed(Lang::En, "E_TIMEOUT"),
                fmt_send_failed(Lang::Zh, "E_TIMEOUT"),
                &["E_TIMEOUT"],
            ),
            (
                fmt_switch_confirm_body(Lang::En, "dev42"),
                fmt_switch_confirm_body(Lang::Zh, "dev42"),
                &["dev42"],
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
        assert_eq!(fmt_item_count(Lang::En, 1), "1 item");
        assert_eq!(fmt_item_count(Lang::Zh, 2), "2 项");
        assert_eq!(fmt_sending_items(Lang::Zh, 5), "发送中 5 项");
    }
}
