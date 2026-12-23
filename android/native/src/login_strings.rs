//! Bilingual strings for sign-in, certificate trust, offline list and sign-out.
//!
//! This module is pure `std` so `tools/ui-preview` can compile it via `#[path]`
//! alongside `src/ui/` without depending on `farwing-client-core`. Callers with
//! `farwing_client_core::i18n::Language` use `auth_flow::ui_lang` to convert.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiLang {
    Zh,
    En,
}

impl UiLang {
    pub(crate) fn from_en_flag(en: bool) -> Self {
        if en { Self::En } else { Self::Zh }
    }

    pub(crate) fn is_en(self) -> bool {
        matches!(self, Self::En)
    }
}

pub(crate) struct LoginStrings {
    pub sign_in_title: &'static str,
    pub server_label: &'static str,
    pub username_label: &'static str,
    pub password_label: &'static str,
    pub server_hint: &'static str,
    pub username_hint: &'static str,
    pub password_hint: &'static str,
    pub server_support: &'static str,
    pub password_support: &'static str,
    pub login_button: &'static str,
    pub cancel_button: &'static str,
    pub retry_restore_button: &'static str,
    pub use_password_button: &'static str,
    pub cert_entry_button: &'static str,
    pub show_password_label: &'static str,
    pub hide_password_label: &'static str,

    pub stage_connecting: &'static str,
    pub stage_registering: &'static str,
    pub stage_verifying: &'static str,
    pub stage_loading: &'static str,
    pub stage_restoring: &'static str,

    pub server_address_invalid: &'static str,
    pub username_invalid: &'static str,
    pub password_invalid: &'static str,
    pub credentials_rejected: &'static str,
    pub network_timeout: &'static str,
    pub network_unreachable: &'static str,
    pub login_failed_generic: &'static str,
    pub task_interrupted: &'static str,
    pub cancelled_notice: &'static str,
    pub bad_saved_session: &'static str,
    pub session_expired: &'static str,
    pub session_expired_http: fn(u16) -> String,
    pub restore_unreachable: &'static str,
    pub cert_untrusted_hint: &'static str,
    pub cert_changed_hint: &'static str,
    pub keystore_fallback_warning: &'static str,

    pub logout_confirm_title: &'static str,
    pub logout_confirm_body: &'static str,
    pub logout_confirm_ok: &'static str,
    pub logout_server_unconfirmed: &'static str,

    pub logout_header_label: &'static str,
    pub refresh_tooltip: &'static str,
    pub refresh_busy_tooltip: &'static str,
    pub offline_cached_banner: fn(&str) -> String,
    pub offline_cached_fallback: &'static str,
    pub offline_retry_button: &'static str,
    pub offline_empty_title: &'static str,

    pub cert_dialog_title: &'static str,
    pub cert_probe_button: &'static str,
    pub cert_reprobe_button: &'static str,
    pub cert_close_button: &'static str,
    pub cert_probing: &'static str,
    pub cert_origin_label: &'static str,
    pub cert_sha_label: &'static str,
    pub cert_subject_label: &'static str,
    pub cert_issuer_label: &'static str,
    pub cert_validity_label: &'static str,
    pub cert_trust_label: &'static str,
    pub cert_trusted_system: &'static str,
    pub cert_untrusted_system: &'static str,
    pub cert_expired_warn: &'static str,
    pub cert_saved_pin_label: &'static str,
    pub cert_pin_match: &'static str,
    pub cert_pin_mismatch: &'static str,
    pub trust_cert_button: &'static str,
    pub update_pin_button: &'static str,
    pub remove_pin_button: &'static str,
    pub cert_pin_saved_hint: &'static str,
    pub cert_no_pin_note: &'static str,
    pub cert_pin_present_note: &'static str,
    pub cert_probe_failed: &'static str,
    pub cert_probe_timeout: &'static str,

    pub reset_identity_button: &'static str,
    pub reset_identity_hint: &'static str,
    pub reset_identity_confirm_title: &'static str,
    pub reset_identity_confirm_body: &'static str,
    pub reset_identity_ok: &'static str,
    pub reset_identity_done: &'static str,
    pub reset_identity_failed: &'static str,
}

const ZH_CN: LoginStrings = LoginStrings {
    sign_in_title: "登录账号",
    server_label: "服务器地址",
    username_label: "用户名",
    password_label: "密码",
    server_hint: "例如 yonder.example.com:8443",
    username_hint: "用户名",
    password_hint: "密码",
    server_support: "仅支持 https:// 连接，路径参数会被忽略",
    password_support: "密码仅用于本次验证，绝不明文落盘",
    login_button: "登录",
    cancel_button: "取消",
    retry_restore_button: "重试恢复登录",
    use_password_button: "使用密码登录",
    cert_entry_button: "服务器证书与指纹",
    show_password_label: "显示密码",
    hide_password_label: "隐藏密码",

    stage_connecting: "正在连接服务器…",
    stage_registering: "正在注册设备…",
    stage_verifying: "正在验证账号…",
    stage_loading: "正在获取设备列表…",
    stage_restoring: "正在恢复上次的登录…",

    server_address_invalid: "服务器地址无效：请填写 https:// 主机或主机:端口，不要含 http:// 或账号密码",
    username_invalid: "用户名不能为空、不能含控制字符且不能超过 128 字节",
    password_invalid: "密码不能为空且不能超过 1024 字节",
    credentials_rejected: "用户名或密码错误，请重新输入",
    network_timeout: "连接服务器超时，请检查网络后重试",
    network_unreachable: "无法连接服务器，请确认服务器在线且地址可达",
    login_failed_generic: "登录失败，请稍后重试",
    task_interrupted: "登录或恢复任务意外中断，请重试",
    cancelled_notice: "已取消本次登录",
    bad_saved_session: "保存的登录凭据不可用，已清除，请重新登录",
    session_expired: "登录已失效，请重新登录",
    session_expired_http: |status| format!("登录已失效（HTTP {status}），请重新登录"),
    restore_unreachable: "暂时无法连接服务器，请重试恢复或使用密码登录",
    cert_untrusted_hint: "服务器证书不受系统信任，请核对指纹后决定是否信任",
    cert_changed_hint: "服务器证书已变更，请重新核对指纹；确认前不会发送密码",
    keystore_fallback_warning: "本机安全存储不可用，密钥或登录凭据已降级保存在应用私有文件中",

    logout_confirm_title: "退出登录？",
    logout_confirm_body: "将断开会话并清除本机登录凭据，同时尝试注销服务端会话；服务器地址和用户名会保留。",
    logout_confirm_ok: "退出登录",
    logout_server_unconfirmed: "本机已退出，服务端注销未确认",

    logout_header_label: "退出",
    refresh_tooltip: "刷新设备列表",
    refresh_busy_tooltip: "正在刷新设备列表",
    offline_cached_banner: |ts| format!("离线模式 · 上次同步 {ts}（UTC）"),
    offline_cached_fallback: "服务器不可达，当前显示上次同步的缓存设备",
    offline_retry_button: "重试连接",
    offline_empty_title: "服务器不可达，暂无缓存设备",

    cert_dialog_title: "服务器证书与指纹安全",
    cert_probe_button: "探测证书",
    cert_reprobe_button: "重新核对",
    cert_close_button: "关闭",
    cert_probing: "正在探测证书…",
    cert_origin_label: "服务器来源",
    cert_sha_label: "SHA-256 指纹（小写十六进制，冒号分隔）",
    cert_subject_label: "Subject（颁发给）",
    cert_issuer_label: "Issuer（颁发者）",
    cert_validity_label: "有效期（UTC）",
    cert_trust_label: "系统根信任状态",
    cert_trusted_system: "受系统根信任",
    cert_untrusted_system: "不受系统根信任（自签名或私有 CA）",
    cert_expired_warn: "警告：证书已过期或尚未生效",
    cert_saved_pin_label: "已保存的信任指纹",
    cert_pin_match: "当前证书与已保存指纹一致",
    cert_pin_mismatch: "当前证书与已保存指纹不一致",
    trust_cert_button: "信任此服务器证书",
    update_pin_button: "更新信任的证书",
    remove_pin_button: "移除本机指纹信任",
    cert_pin_saved_hint: "证书指纹已信任并保存，可直接点击登录",
    cert_no_pin_note: "该服务器来源尚未固定证书指纹",
    cert_pin_present_note: "该服务器来源已保存指纹固定",
    cert_probe_failed: "无法获取证书指纹：服务器不可达或未提供 TLS 服务",
    cert_probe_timeout: "探测证书超时，请检查网络后重试",

    reset_identity_button: "重置本机登录身份",
    reset_identity_hint: "用于密钥异常且自愈失败的兜底：清除本机密钥与旧设备绑定后重新注册。",
    reset_identity_confirm_title: "重置本机登录身份？",
    reset_identity_confirm_body: "将删除本机设备密钥与登录 token，清空旧 device_id 与服务器绑定，下次登录重新生成密钥注册。服务器与用户名保留。",
    reset_identity_ok: "重置身份",
    reset_identity_done: "本机登录身份已重置，请重新登录",
    reset_identity_failed: "重置本机身份时写入失败，请重试",
};

const EN: LoginStrings = LoginStrings {
    sign_in_title: "Sign in",
    server_label: "Server address",
    username_label: "Username",
    password_label: "Password",
    server_hint: "e.g. yonder.example.com:8443",
    username_hint: "Username",
    password_hint: "Password",
    server_support: "Uses https:// only; paths are ignored",
    password_support: "Used only for this sign-in and never saved in clear text",
    login_button: "Sign in",
    cancel_button: "Cancel",
    retry_restore_button: "Retry restore",
    use_password_button: "Use password",
    cert_entry_button: "Server certificate",
    show_password_label: "Show password",
    hide_password_label: "Hide password",

    stage_connecting: "Connecting to server…",
    stage_registering: "Registering device…",
    stage_verifying: "Verifying account…",
    stage_loading: "Loading devices…",
    stage_restoring: "Restoring last sign-in…",

    server_address_invalid: "Invalid server address: use an https:// host or host:port without http:// or credentials",
    username_invalid: "Username must be non-empty, have no control characters and fit in 128 bytes",
    password_invalid: "Password must be non-empty and at most 1024 bytes",
    credentials_rejected: "Incorrect username or password",
    network_timeout: "Connection to the server timed out. Check your network and retry.",
    network_unreachable: "Cannot reach the server. Check that it is online and reachable.",
    login_failed_generic: "Sign-in failed. Please try again.",
    task_interrupted: "Sign-in or restore task stopped unexpectedly. Please retry.",
    cancelled_notice: "Sign-in cancelled",
    bad_saved_session: "Saved credentials were unreadable and have been cleared. Please sign in again.",
    session_expired: "Your session has expired. Please sign in again.",
    session_expired_http: |status| {
        format!("Session expired (HTTP {status}). Please sign in again.")
    },
    restore_unreachable: "Server unreachable for now. Retry restoring or sign in with password.",
    cert_untrusted_hint: "Server certificate is not trusted by system roots. Verify its fingerprint to trust it.",
    cert_changed_hint: "Server certificate changed. Verify the new fingerprint; your password is not sent before confirmation.",
    keystore_fallback_warning: "Secure storage unavailable; keys or tokens are kept in private app files as a fallback.",

    logout_confirm_title: "Sign out?",
    logout_confirm_body: "Closes the session and clears credentials on this device, and tries to revoke the server session. Server and username are kept.",
    logout_confirm_ok: "Sign out",
    logout_server_unconfirmed: "Signed out on this device, but server logout was not confirmed",

    logout_header_label: "Sign out",
    refresh_tooltip: "Refresh device list",
    refresh_busy_tooltip: "Refreshing device list",
    offline_cached_banner: |ts| format!("Offline mode · Last synced {ts} UTC"),
    offline_cached_fallback: "Server unreachable. Showing the last synced cached devices.",
    offline_retry_button: "Retry connection",
    offline_empty_title: "Server unreachable and no cached devices",

    cert_dialog_title: "Server certificate and fingerprint",
    cert_probe_button: "Probe certificate",
    cert_reprobe_button: "Re-verify",
    cert_close_button: "Close",
    cert_probing: "Probing certificate…",
    cert_origin_label: "Origin",
    cert_sha_label: "SHA-256 fingerprint (lower-case hex, colon-separated)",
    cert_subject_label: "Subject",
    cert_issuer_label: "Issuer",
    cert_validity_label: "Validity (UTC)",
    cert_trust_label: "System trust",
    cert_trusted_system: "Trusted by system roots",
    cert_untrusted_system: "Not trusted by system roots (self-signed or private CA)",
    cert_expired_warn: "Warning: certificate is expired or not yet valid",
    cert_saved_pin_label: "Saved pinned fingerprint",
    cert_pin_match: "Matches the saved fingerprint pin",
    cert_pin_mismatch: "Does NOT match the saved fingerprint pin",
    trust_cert_button: "Trust this server certificate",
    update_pin_button: "Update trusted certificate",
    remove_pin_button: "Remove saved pin",
    cert_pin_saved_hint: "Certificate pin saved and trusted. Tap Sign in to continue.",
    cert_no_pin_note: "No certificate pin saved for this origin",
    cert_pin_present_note: "A certificate pin is saved for this origin",
    cert_probe_failed: "Could not fetch certificate: server unreachable or TLS unavailable",
    cert_probe_timeout: "Certificate probe timed out. Check the network and retry.",

    reset_identity_button: "Reset device identity",
    reset_identity_hint: "Last-resort recovery for broken local keys: clears device keys and old binding so the next sign-in re-registers.",
    reset_identity_confirm_title: "Reset device identity?",
    reset_identity_confirm_body: "Deletes device keys and session token and clears the old device ID and server binding. The next sign-in generates a new key. Server and username are kept.",
    reset_identity_ok: "Reset identity",
    reset_identity_done: "Device identity reset. Please sign in again.",
    reset_identity_failed: "Failed to write reset identity. Please try again.",
};

pub(crate) fn text_for(lang: UiLang) -> &'static LoginStrings {
    match lang {
        UiLang::Zh => &ZH_CN,
        UiLang::En => &EN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pair_of_new_strings_is_populated_in_zh_and_en() {
        let zh = text_for(UiLang::Zh);
        let en = text_for(UiLang::En);
        let pairs = [
            (zh.sign_in_title, en.sign_in_title),
            (zh.server_label, en.server_label),
            (zh.username_label, en.username_label),
            (zh.password_label, en.password_label),
            (zh.server_hint, en.server_hint),
            (zh.username_hint, en.username_hint),
            (zh.password_hint, en.password_hint),
            (zh.server_support, en.server_support),
            (zh.password_support, en.password_support),
            (zh.login_button, en.login_button),
            (zh.cancel_button, en.cancel_button),
            (zh.retry_restore_button, en.retry_restore_button),
            (zh.use_password_button, en.use_password_button),
            (zh.cert_entry_button, en.cert_entry_button),
            (zh.show_password_label, en.show_password_label),
            (zh.hide_password_label, en.hide_password_label),
            (zh.stage_connecting, en.stage_connecting),
            (zh.stage_registering, en.stage_registering),
            (zh.stage_verifying, en.stage_verifying),
            (zh.stage_loading, en.stage_loading),
            (zh.stage_restoring, en.stage_restoring),
            (zh.server_address_invalid, en.server_address_invalid),
            (zh.username_invalid, en.username_invalid),
            (zh.password_invalid, en.password_invalid),
            (zh.credentials_rejected, en.credentials_rejected),
            (zh.network_timeout, en.network_timeout),
            (zh.network_unreachable, en.network_unreachable),
            (zh.login_failed_generic, en.login_failed_generic),
            (zh.task_interrupted, en.task_interrupted),
            (zh.cancelled_notice, en.cancelled_notice),
            (zh.bad_saved_session, en.bad_saved_session),
            (zh.session_expired, en.session_expired),
            (zh.restore_unreachable, en.restore_unreachable),
            (zh.cert_untrusted_hint, en.cert_untrusted_hint),
            (zh.cert_changed_hint, en.cert_changed_hint),
            (zh.keystore_fallback_warning, en.keystore_fallback_warning),
            (zh.logout_confirm_title, en.logout_confirm_title),
            (zh.logout_confirm_body, en.logout_confirm_body),
            (zh.logout_confirm_ok, en.logout_confirm_ok),
            (zh.logout_server_unconfirmed, en.logout_server_unconfirmed),
            (zh.logout_header_label, en.logout_header_label),
            (zh.refresh_tooltip, en.refresh_tooltip),
            (zh.refresh_busy_tooltip, en.refresh_busy_tooltip),
            (zh.offline_cached_fallback, en.offline_cached_fallback),
            (zh.offline_retry_button, en.offline_retry_button),
            (zh.offline_empty_title, en.offline_empty_title),
            (zh.cert_dialog_title, en.cert_dialog_title),
            (zh.cert_probe_button, en.cert_probe_button),
            (zh.cert_reprobe_button, en.cert_reprobe_button),
            (zh.cert_close_button, en.cert_close_button),
            (zh.cert_probing, en.cert_probing),
            (zh.cert_origin_label, en.cert_origin_label),
            (zh.cert_sha_label, en.cert_sha_label),
            (zh.cert_subject_label, en.cert_subject_label),
            (zh.cert_issuer_label, en.cert_issuer_label),
            (zh.cert_validity_label, en.cert_validity_label),
            (zh.cert_trust_label, en.cert_trust_label),
            (zh.cert_trusted_system, en.cert_trusted_system),
            (zh.cert_untrusted_system, en.cert_untrusted_system),
            (zh.cert_expired_warn, en.cert_expired_warn),
            (zh.cert_saved_pin_label, en.cert_saved_pin_label),
            (zh.cert_pin_match, en.cert_pin_match),
            (zh.cert_pin_mismatch, en.cert_pin_mismatch),
            (zh.trust_cert_button, en.trust_cert_button),
            (zh.update_pin_button, en.update_pin_button),
            (zh.remove_pin_button, en.remove_pin_button),
            (zh.cert_pin_saved_hint, en.cert_pin_saved_hint),
            (zh.cert_no_pin_note, en.cert_no_pin_note),
            (zh.cert_pin_present_note, en.cert_pin_present_note),
            (zh.cert_probe_failed, en.cert_probe_failed),
            (zh.cert_probe_timeout, en.cert_probe_timeout),
            (zh.reset_identity_button, en.reset_identity_button),
            (zh.reset_identity_hint, en.reset_identity_hint),
            (
                zh.reset_identity_confirm_title,
                en.reset_identity_confirm_title,
            ),
            (
                zh.reset_identity_confirm_body,
                en.reset_identity_confirm_body,
            ),
            (zh.reset_identity_ok, en.reset_identity_ok),
            (zh.reset_identity_done, en.reset_identity_done),
            (zh.reset_identity_failed, en.reset_identity_failed),
        ];
        for (z, e) in pairs {
            assert!(!z.trim().is_empty() && !e.trim().is_empty());
            assert_ne!(z, e, "zh/en pair must both be translated: {z}");
        }
        assert!((zh.offline_cached_banner)("2026-12-23 10:00").contains("2026-12-23 10:00"));
        assert!((en.offline_cached_banner)("2026-12-23 10:00").contains("2026-12-23 10:00"));
        assert_eq!(
            (zh.session_expired_http)(401),
            "登录已失效（HTTP 401），请重新登录"
        );
        assert_eq!(
            (en.session_expired_http)(401),
            "Session expired (HTTP 401). Please sign in again."
        );
        assert!(zh.keystore_fallback_warning.contains("降级"));
        assert!(en.keystore_fallback_warning.contains("Secure storage"));
    }
}
