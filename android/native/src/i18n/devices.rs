//! Bilingual resources for the device list, device detail page, empty states and sync age.
//!
//! Pure `std` and self-contained apart from `super::Lang`. Business logic selects
//! states through enums or wire status codes, never by comparing localized text.

use super::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceListEmptyKind {
    Loading,
    OfflineUncached,
    RequestFailed,
    EmptyAccount,
}

impl DeviceListEmptyKind {
    pub const ALL: [DeviceListEmptyKind; 4] = [
        DeviceListEmptyKind::Loading,
        DeviceListEmptyKind::OfflineUncached,
        DeviceListEmptyKind::RequestFailed,
        DeviceListEmptyKind::EmptyAccount,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePresence {
    Online,
    Offline,
    LastOnline,
    LastOffline,
    Unknown,
}

impl DevicePresence {
    pub const ALL: [DevicePresence; 5] = [
        DevicePresence::Online,
        DevicePresence::Offline,
        DevicePresence::LastOnline,
        DevicePresence::LastOffline,
        DevicePresence::Unknown,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionBlock {
    SelfDevice,
    ServerOffline,
    Connecting,
    DeviceOffline,
    StatusUnknown,
}

impl ConnectionBlock {
    pub const ALL: [ConnectionBlock; 5] = [
        ConnectionBlock::SelfDevice,
        ConnectionBlock::ServerOffline,
        ConnectionBlock::Connecting,
        ConnectionBlock::DeviceOffline,
        ConnectionBlock::StatusUnknown,
    ];
}

#[derive(Clone, Copy, Debug)]
pub struct DevicesText {
    pub page_title: &'static str,
    pub device_list_title: &'static str,
    pub device_details: &'static str,
    pub back: &'static str,
    pub refresh: &'static str,
    pub refresh_tooltip: &'static str,
    pub refresh_busy_tooltip: &'static str,
    pub refresh_status_tooltip: &'static str,
    pub sign_out: &'static str,
    pub connected_server: &'static str,
    pub disconnected_stale: &'static str,
    pub offline_cached_fallback: &'static str,
    pub last_sync_label: &'static str,
    pub retry_connection: &'static str,
    pub retry: &'static str,
    pub status_label: &'static str,
    pub online: &'static str,
    pub offline: &'static str,
    pub last_online: &'static str,
    pub last_offline: &'static str,
    pub status_unknown: &'static str,
    pub current_badge: &'static str,
    pub current_device: &'static str,
    pub local_device: &'static str,
    pub shared_badge: &'static str,
    pub shared_device: &'static str,
    pub alias: &'static str,
    pub unnamed_device: &'static str,
    pub platform: &'static str,
    pub system_label: &'static str,
    pub unknown: &'static str,
    pub version: &'static str,
    pub client_version: &'static str,
    pub owner: &'static str,
    pub owner_account: &'static str,
    pub device_id: &'static str,
    pub watch: &'static str,
    pub control: &'static str,
    pub connect_and_control: &'static str,
    pub watch_only: &'static str,
    pub watch_settings: &'static str,
    pub file_transfer: &'static str,
    pub microphone_config_status: &'static str,
    pub microphone_config_ready: &'static str,
    pub microphone_config_unsupported: &'static str,
    pub empty_loading_title: &'static str,
    pub empty_loading_body: &'static str,
    pub empty_offline_title: &'static str,
    pub empty_offline_body: &'static str,
    pub empty_error_title: &'static str,
    pub empty_error_body: &'static str,
    pub empty_account_title: &'static str,
    pub empty_account_body: &'static str,
    pub load_failed_prefix: &'static str,
    pub blocked_self: &'static str,
    pub blocked_server_offline: &'static str,
    pub connecting: &'static str,
    pub blocked_offline: &'static str,
    pub blocked_status_unknown: &'static str,
}

pub static DEVICES_ZH: DevicesText = DevicesText {
    page_title: "设备",
    device_list_title: "设备列表",
    device_details: "设备详情",
    back: "返回",
    refresh: "刷新",
    refresh_tooltip: "刷新设备列表",
    refresh_busy_tooltip: "正在刷新设备列表",
    refresh_status_tooltip: "刷新设备状态",
    sign_out: "退出",
    connected_server: "已连接服务器",
    disconnected_stale: "未连接 · 上次同步的状态",
    offline_cached_fallback: "服务器不可达，当前显示上次同步的缓存设备",
    last_sync_label: "上次同步",
    retry_connection: "重试连接",
    retry: "重试",
    status_label: "状态",
    online: "在线",
    offline: "离线",
    last_online: "上次在线",
    last_offline: "上次离线",
    status_unknown: "状态未知",
    current_badge: "本机",
    current_device: "当前设备",
    local_device: "本机设备",
    shared_badge: "共享",
    shared_device: "共享设备",
    alias: "别名",
    unnamed_device: "未命名设备",
    platform: "平台",
    system_label: "系统",
    unknown: "未知",
    version: "版本",
    client_version: "客户端版本",
    owner: "所有者",
    owner_account: "所属账号",
    device_id: "设备 ID",
    watch: "观看",
    control: "控制",
    connect_and_control: "连接并控制",
    watch_only: "仅观看",
    watch_settings: "观看设置",
    file_transfer: "文件传输",
    microphone_config_status: "麦克风配置状态",
    microphone_config_ready: "麦克风编码已协商",
    microphone_config_unsupported: "被控端未协商麦克风编码参数",
    empty_loading_title: "正在加载设备列表…",
    empty_loading_body: "正在从服务器获取这台账号下的设备，请稍候。",
    empty_offline_title: "服务器未连接，暂无缓存设备",
    empty_offline_body: "连接服务器后即可加载设备列表，也可以点按重试连接。",
    empty_error_title: "无法加载设备列表",
    empty_error_body: "设备列表请求失败，请检查网络连接后重试。",
    empty_account_title: "还没有设备",
    empty_account_body: "登录后，这台账号下的设备会出现在这里。",
    load_failed_prefix: "无法加载设备列表",
    blocked_self: "本机不能观看或控制自己。",
    blocked_server_offline: "服务器未连接，暂时无法观看或控制。",
    connecting: "正在连接…",
    blocked_offline: "设备离线，暂时无法观看或控制。",
    blocked_status_unknown: "设备状态未知，请刷新后重试。",
};

pub static DEVICES_EN: DevicesText = DevicesText {
    page_title: "Devices",
    device_list_title: "Device list",
    device_details: "Device details",
    back: "Back",
    refresh: "Refresh",
    refresh_tooltip: "Refresh device list",
    refresh_busy_tooltip: "Refreshing device list",
    refresh_status_tooltip: "Refresh device status",
    sign_out: "Sign out",
    connected_server: "Connected to server",
    disconnected_stale: "Disconnected - showing last synced status",
    offline_cached_fallback: "Server unreachable. Showing the last synced cached devices.",
    last_sync_label: "Last synced",
    retry_connection: "Retry connection",
    retry: "Retry",
    status_label: "Status",
    online: "Online",
    offline: "Offline",
    last_online: "Last online",
    last_offline: "Last offline",
    status_unknown: "Status unknown",
    current_badge: "This device",
    current_device: "Current device",
    local_device: "Local device",
    shared_badge: "Shared",
    shared_device: "Shared device",
    alias: "Alias",
    unnamed_device: "Unnamed device",
    platform: "Platform",
    system_label: "System",
    unknown: "Unknown",
    version: "Version",
    client_version: "Client version",
    owner: "Owner",
    owner_account: "Owner account",
    device_id: "Device ID",
    watch: "Watch",
    control: "Control",
    connect_and_control: "Connect and control",
    watch_only: "Watch only",
    watch_settings: "Viewing settings",
    file_transfer: "File transfer",
    microphone_config_status: "Microphone configuration",
    microphone_config_ready: "Microphone format negotiated",
    microphone_config_unsupported: "Host has not negotiated microphone format",
    empty_loading_title: "Loading device list...",
    empty_loading_body: "Fetching devices for this account from the server. Please wait.",
    empty_offline_title: "Server disconnected, no cached devices",
    empty_offline_body: "Connect to the server to load devices, or tap retry connection.",
    empty_error_title: "Unable to load device list",
    empty_error_body: "The device list request failed. Check your network connection and try again.",
    empty_account_title: "No devices yet",
    empty_account_body: "Devices on this account will appear here after sign-in.",
    load_failed_prefix: "Unable to load device list",
    blocked_self: "This device cannot watch or control itself.",
    blocked_server_offline: "Server disconnected. Watching and control are unavailable right now.",
    connecting: "Connecting...",
    blocked_offline: "Device is offline. Watching and control are unavailable right now.",
    blocked_status_unknown: "Device status is unknown. Refresh and try again.",
};

pub fn devices_t(lang: Lang) -> &'static DevicesText {
    match lang {
        Lang::Zh => &DEVICES_ZH,
        Lang::En => &DEVICES_EN,
    }
}

pub fn empty_title(lang: Lang, kind: DeviceListEmptyKind) -> &'static str {
    let s = devices_t(lang);
    match kind {
        DeviceListEmptyKind::Loading => s.empty_loading_title,
        DeviceListEmptyKind::OfflineUncached => s.empty_offline_title,
        DeviceListEmptyKind::RequestFailed => s.empty_error_title,
        DeviceListEmptyKind::EmptyAccount => s.empty_account_title,
    }
}

pub fn empty_body(lang: Lang, kind: DeviceListEmptyKind) -> &'static str {
    let s = devices_t(lang);
    match kind {
        DeviceListEmptyKind::Loading => s.empty_loading_body,
        DeviceListEmptyKind::OfflineUncached => s.empty_offline_body,
        DeviceListEmptyKind::RequestFailed => s.empty_error_body,
        DeviceListEmptyKind::EmptyAccount => s.empty_account_body,
    }
}

pub fn presence_label(lang: Lang, presence: DevicePresence) -> &'static str {
    let s = devices_t(lang);
    match presence {
        DevicePresence::Online => s.online,
        DevicePresence::Offline => s.offline,
        DevicePresence::LastOnline => s.last_online,
        DevicePresence::LastOffline => s.last_offline,
        DevicePresence::Unknown => s.status_unknown,
    }
}

/// Maps wire status (`"online"` / `"offline"`) plus presence-link health to a label.
pub fn status_label(lang: Lang, status: &str, server_online: bool) -> &'static str {
    if status.eq_ignore_ascii_case("online") {
        presence_label(
            lang,
            if server_online {
                DevicePresence::Online
            } else {
                DevicePresence::LastOnline
            },
        )
    } else if status.eq_ignore_ascii_case("offline") {
        presence_label(
            lang,
            if server_online {
                DevicePresence::Offline
            } else {
                DevicePresence::LastOffline
            },
        )
    } else {
        devices_t(lang).status_unknown
    }
}

/// Platform brand names stay as-is; an empty platform falls back to localized "Unknown".
pub fn platform_text(lang: Lang, platform: &str) -> &str {
    if platform.trim().is_empty() {
        devices_t(lang).unknown
    } else {
        platform
    }
}

pub fn connection_block_text(lang: Lang, block: ConnectionBlock) -> &'static str {
    let s = devices_t(lang);
    match block {
        ConnectionBlock::SelfDevice => s.blocked_self,
        ConnectionBlock::ServerOffline => s.blocked_server_offline,
        ConnectionBlock::Connecting => s.connecting,
        ConnectionBlock::DeviceOffline => s.blocked_offline,
        ConnectionBlock::StatusUnknown => s.blocked_status_unknown,
    }
}

pub fn sync_age_text(lang: Lang, elapsed_secs: u64) -> String {
    if elapsed_secs < 10 {
        if lang.is_zh() {
            "刚刚同步".to_owned()
        } else {
            "Synced just now".to_owned()
        }
    } else if elapsed_secs < 60 {
        if lang.is_zh() {
            format!("{elapsed_secs} 秒前同步")
        } else {
            format!("Synced {elapsed_secs}s ago")
        }
    } else {
        let minutes = elapsed_secs / 60;
        if lang.is_zh() {
            format!("{minutes} 分钟前同步")
        } else {
            format!("Synced {minutes}m ago")
        }
    }
}

pub fn device_count_text(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("{n} 台设备")
    } else if n == 1 {
        "1 device".to_owned()
    } else {
        format!("{n} devices")
    }
}

pub fn synced_count_text(lang: Lang, n: usize) -> String {
    if lang.is_zh() {
        format!("已同步 {n} 台设备")
    } else if n == 1 {
        "Synced 1 device".to_owned()
    } else {
        format!("Synced {n} devices")
    }
}

pub fn device_load_failed(lang: Lang, status_hint: &str) -> String {
    let prefix = devices_t(lang).load_failed_prefix;
    let hint = status_hint.trim();
    if hint.is_empty() {
        prefix.to_owned()
    } else if lang.is_zh() {
        format!("{prefix}：{hint}")
    } else {
        format!("{prefix}: {hint}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_tables_are_complete_and_english_is_ascii() {
        let zh = &DEVICES_ZH;
        let en = &DEVICES_EN;
        let pairs = [
            (zh.page_title, en.page_title),
            (zh.device_list_title, en.device_list_title),
            (zh.device_details, en.device_details),
            (zh.back, en.back),
            (zh.refresh, en.refresh),
            (zh.refresh_tooltip, en.refresh_tooltip),
            (zh.refresh_busy_tooltip, en.refresh_busy_tooltip),
            (zh.refresh_status_tooltip, en.refresh_status_tooltip),
            (zh.sign_out, en.sign_out),
            (zh.connected_server, en.connected_server),
            (zh.disconnected_stale, en.disconnected_stale),
            (zh.offline_cached_fallback, en.offline_cached_fallback),
            (zh.last_sync_label, en.last_sync_label),
            (zh.retry_connection, en.retry_connection),
            (zh.retry, en.retry),
            (zh.status_label, en.status_label),
            (zh.online, en.online),
            (zh.offline, en.offline),
            (zh.last_online, en.last_online),
            (zh.last_offline, en.last_offline),
            (zh.status_unknown, en.status_unknown),
            (zh.current_badge, en.current_badge),
            (zh.current_device, en.current_device),
            (zh.local_device, en.local_device),
            (zh.shared_badge, en.shared_badge),
            (zh.shared_device, en.shared_device),
            (zh.alias, en.alias),
            (zh.unnamed_device, en.unnamed_device),
            (zh.platform, en.platform),
            (zh.system_label, en.system_label),
            (zh.unknown, en.unknown),
            (zh.version, en.version),
            (zh.client_version, en.client_version),
            (zh.owner, en.owner),
            (zh.owner_account, en.owner_account),
            (zh.device_id, en.device_id),
            (zh.watch, en.watch),
            (zh.control, en.control),
            (zh.connect_and_control, en.connect_and_control),
            (zh.watch_only, en.watch_only),
            (zh.watch_settings, en.watch_settings),
            (zh.file_transfer, en.file_transfer),
            (zh.microphone_config_status, en.microphone_config_status),
            (zh.microphone_config_ready, en.microphone_config_ready),
            (
                zh.microphone_config_unsupported,
                en.microphone_config_unsupported,
            ),
            (zh.empty_loading_title, en.empty_loading_title),
            (zh.empty_loading_body, en.empty_loading_body),
            (zh.empty_offline_title, en.empty_offline_title),
            (zh.empty_offline_body, en.empty_offline_body),
            (zh.empty_error_title, en.empty_error_title),
            (zh.empty_error_body, en.empty_error_body),
            (zh.empty_account_title, en.empty_account_title),
            (zh.empty_account_body, en.empty_account_body),
            (zh.load_failed_prefix, en.load_failed_prefix),
            (zh.blocked_self, en.blocked_self),
            (zh.blocked_server_offline, en.blocked_server_offline),
            (zh.connecting, en.connecting),
            (zh.blocked_offline, en.blocked_offline),
            (zh.blocked_status_unknown, en.blocked_status_unknown),
        ];
        assert_eq!(pairs.len(), 59);
        for (index, (z, e)) in pairs.iter().enumerate() {
            assert!(!z.trim().is_empty(), "zh field #{index} is empty");
            assert!(e.is_ascii(), "en field #{index} is not pure ASCII: {e:?}");
        }
        assert_eq!(devices_t(Lang::Zh).online, DEVICES_ZH.online);
        assert_eq!(devices_t(Lang::En).online, DEVICES_EN.online);
    }

    #[test]
    fn empty_kind_covers_all_four_variants_in_both_languages() {
        assert_eq!(DeviceListEmptyKind::ALL.len(), 4);
        for kind in DeviceListEmptyKind::ALL {
            let zt = empty_title(Lang::Zh, kind);
            let zb = empty_body(Lang::Zh, kind);
            let et = empty_title(Lang::En, kind);
            let eb = empty_body(Lang::En, kind);
            assert!(
                !zt.is_empty() && !zb.is_empty(),
                "zh empty missing for {kind:?}"
            );
            assert!(
                !et.is_empty() && !eb.is_empty(),
                "en empty missing for {kind:?}"
            );
            assert!(et.is_ascii(), "en title not ASCII: {et}");
            assert!(eb.is_ascii(), "en body not ASCII: {eb}");
        }
        assert_eq!(
            empty_title(Lang::Zh, DeviceListEmptyKind::Loading),
            "正在加载设备列表…"
        );
        assert_eq!(
            empty_title(Lang::Zh, DeviceListEmptyKind::OfflineUncached),
            "服务器未连接，暂无缓存设备"
        );
        assert_eq!(
            empty_title(Lang::Zh, DeviceListEmptyKind::RequestFailed),
            "无法加载设备列表"
        );
        assert_eq!(
            empty_title(Lang::Zh, DeviceListEmptyKind::EmptyAccount),
            "还没有设备"
        );
    }

    #[test]
    fn presence_and_connection_block_enums_cover_every_variant() {
        assert_eq!(DevicePresence::ALL.len(), 5);
        for p in DevicePresence::ALL {
            assert!(!presence_label(Lang::Zh, p).is_empty());
            let en = presence_label(Lang::En, p);
            assert!(en.is_ascii() && !en.is_empty(), "bad en presence: {en}");
        }
        assert_eq!(ConnectionBlock::ALL.len(), 5);
        for b in ConnectionBlock::ALL {
            assert!(!connection_block_text(Lang::Zh, b).is_empty());
            let en = connection_block_text(Lang::En, b);
            assert!(en.is_ascii() && !en.is_empty(), "bad en block: {en}");
        }
        assert_eq!(status_label(Lang::Zh, "online", true), "在线");
        assert_eq!(status_label(Lang::Zh, "offline", true), "离线");
        assert_eq!(status_label(Lang::Zh, "online", false), "上次在线");
        assert_eq!(status_label(Lang::Zh, "offline", false), "上次离线");
        assert_eq!(status_label(Lang::En, "other", true), "Status unknown");
        assert_eq!(platform_text(Lang::Zh, "Android"), "Android");
        assert_eq!(platform_text(Lang::Zh, ""), "未知");
        assert_eq!(platform_text(Lang::En, ""), "Unknown");
    }

    #[test]
    fn sync_age_text_covers_three_buckets_and_boundaries() {
        assert_eq!(sync_age_text(Lang::Zh, 5), "刚刚同步");
        assert_eq!(sync_age_text(Lang::En, 5), "Synced just now");
        assert!(sync_age_text(Lang::En, 5).is_ascii());

        let en30 = sync_age_text(Lang::En, 30);
        let zh30 = sync_age_text(Lang::Zh, 30);
        assert_eq!(en30, "Synced 30s ago");
        assert_eq!(zh30, "30 秒前同步");
        assert!(en30.is_ascii() && en30.contains("30"));
        assert!(zh30.contains("30"));

        // 300 seconds is rendered in whole minutes (5m), so it carries "5".
        let en300 = sync_age_text(Lang::En, 300);
        let zh300 = sync_age_text(Lang::Zh, 300);
        assert_eq!(en300, "Synced 5m ago");
        assert_eq!(zh300, "5 分钟前同步");
        assert!(en300.is_ascii() && en300.contains("5"));
        assert!(zh300.contains('5'));

        assert_eq!(sync_age_text(Lang::En, 9), "Synced just now");
        assert!(sync_age_text(Lang::En, 10).contains("10"));
        assert!(sync_age_text(Lang::Zh, 59).contains("59"));
        assert_eq!(sync_age_text(Lang::En, 60), "Synced 1m ago");
    }

    #[test]
    fn parameterized_helpers_include_ascii_args_and_stay_ascii_in_english() {
        for n in [0usize, 1, 3] {
            let needle = n.to_string();
            for text in [
                device_count_text(Lang::En, n),
                synced_count_text(Lang::En, n),
            ] {
                assert!(text.is_ascii(), "en not ASCII: {text}");
                assert!(text.contains(&needle), "en missing {needle}: {text}");
            }
            for text in [
                device_count_text(Lang::Zh, n),
                synced_count_text(Lang::Zh, n),
            ] {
                assert!(!text.is_empty());
                assert!(text.contains(&needle), "zh missing {needle}: {text}");
            }
        }
        assert_eq!(device_count_text(Lang::En, 1), "1 device");
        assert_eq!(device_count_text(Lang::En, 3), "3 devices");
        assert_eq!(synced_count_text(Lang::Zh, 3), "已同步 3 台设备");

        for hint in ["HTTP 503", "E_TIMEOUT"] {
            let en = device_load_failed(Lang::En, hint);
            let zh = device_load_failed(Lang::Zh, hint);
            assert!(en.is_ascii() && en.contains(hint), "bad en: {en}");
            assert!(zh.contains(hint), "bad zh: {zh}");
        }
        assert_eq!(device_load_failed(Lang::Zh, ""), "无法加载设备列表");
        assert!(device_load_failed(Lang::En, "  ").is_ascii());
    }
}

pub fn fmt_cached_device_count(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("缓存 {} 台设备", p0),
        Lang::En => format!("{} devices cached", p0),
    }
}
