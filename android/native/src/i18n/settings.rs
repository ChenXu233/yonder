//! Bilingual strings for Android viewing settings, display/camera pages, and
//! shared generic controls (`ui/settings.rs`, `settings_extra.rs`,
//! `display_ui.rs`, `ui/controls.rs`).
//!
//! Pure `std` resources: business code selects by enum variant or ASCII reason
//! code and passes the resulting strings to UI rows; it never parses translated
//! text back into logic.

use super::Lang;

/// Strings for the viewing settings page and extra settings categories.
#[derive(Clone, Copy, Debug)]
pub struct SettingsText {
    // Category tabs, subpages, and `ui/settings.rs` rows.
    pub cat_quality: &'static str,
    pub cat_codec: &'static str,
    pub cat_sound: &'static str,
    pub cat_extra: &'static str,
    pub subpage_codec: &'static str,
    pub subpage_weak_network: &'static str,
    pub back: &'static str,
    pub follow_screen: &'static str,
    pub auto: &'static str,
    pub auto_negotiate: &'static str,
    pub lossless_selected: &'static str,
    pub quality_tiers: &'static str,
    pub lossless: &'static str,
    pub chroma_444_truecolor: &'static str,
    pub lossless_needs_codec_page: &'static str,
    pub lossless_codec_hint: &'static str,
    pub custom_bitrate: &'static str,
    pub bitrate_limit: &'static str,
    pub frame_rate: &'static str,
    pub frame_rate_auto: &'static str,
    pub limit_label: &'static str,
    pub current_value: &'static str,
    pub unit_mbps: &'static str,
    pub unit_fps: &'static str,
    pub weak_network_policy: &'static str,
    pub weak_network_reduce: &'static str,
    pub share_settings: &'static str,
    pub copy_link: &'static str,
    pub minus_sign: &'static str,

    // Codec, 10-bit / 4:4:4 / HDR, and decoder summary.
    pub codec_auto: &'static str,
    pub codec_h264: &'static str,
    pub codec_h265: &'static str,
    pub codec_av1: &'static str,
    pub codec_change_note: &'static str,
    pub codec_preference_group: &'static str,
    pub decode_color_group: &'static str,
    pub allow_10bit: &'static str,
    pub allow_10bit_hint: &'static str,
    pub software_444: &'static str,
    pub software_444_hint: &'static str,
    pub lossless_quality: &'static str,
    pub lossless_quality_hint_on: &'static str,
    pub need_software_444_first: &'static str,
    pub chroma_444_keep_tier: &'static str,
    pub chroma_444_included_in_lossless: &'static str,
    pub chroma_444_only_hint: &'static str,
    pub request_hdr: &'static str,
    pub request_hdr_hint: &'static str,
    pub decoder_declaration_group: &'static str,
    pub dec_h264_hw: &'static str,
    pub dec_h264_sw: &'static str,
    pub dec_h264_444_sw: &'static str,
    pub dec_hevc_main10: &'static str,
    pub dec_h265_hw: &'static str,
    pub dec_h265_sw: &'static str,
    pub dec_av1_hw: &'static str,
    pub dec_av1_sw: &'static str,
    pub no_decoder_available: &'static str,
    pub decoder_estimate_note: &'static str,

    // Sound category.
    pub host_volume: &'static str,
    pub mute_host: &'static str,
    pub mute_host_hint: &'static str,
    pub mic_panel_note: &'static str,

    // Clipboard, picture tools (sharpen/filter/crosshair/grid), storage.
    pub clipboard_group: &'static str,
    pub clipboard_sync: &'static str,
    pub clipboard_sync_hint: &'static str,
    pub clipboard_files: &'static str,
    pub clipboard_files_hint: &'static str,
    pub pull_clipboard_now: &'static str,
    pub pull_clipboard_need_session: &'static str,
    pub picture_tools_group: &'static str,
    pub sharpen: &'static str,
    pub sharpen_hint: &'static str,
    pub color_filter: &'static str,
    pub filter_standard: &'static str,
    pub filter_standard_hint: &'static str,
    pub filter_vivid: &'static str,
    pub filter_vivid_hint: &'static str,
    pub filter_night: &'static str,
    pub filter_night_hint: &'static str,
    pub filter_mono: &'static str,
    pub filter_mono_hint: &'static str,
    pub filter_warm: &'static str,
    pub filter_warm_hint: &'static str,
    pub show_crosshair: &'static str,
    pub show_crosshair_hint: &'static str,
    pub show_grid: &'static str,
    pub show_grid_hint: &'static str,
    pub storage_permissions_group: &'static str,
    pub all_files_access: &'static str,
    pub permission_granted: &'static str,
    pub permission_not_granted: &'static str,
    pub browse_all_storage: &'static str,
    pub browse_all_storage_hint: &'static str,
    pub open_system_permissions: &'static str,

    // Theme, language, touchpad/scroll, background audio, accessibility, license.
    pub appearance_theme: &'static str,
    pub theme_system: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub theme_hint: &'static str,
    pub ui_language: &'static str,
    pub lang_zh_cn: &'static str,
    pub lang_en: &'static str,
    pub touchpad_sensitivity: &'static str,
    pub touchpad_sensitivity_hint: &'static str,
    pub natural_scroll: &'static str,
    pub scroll_direction_note: &'static str,
    pub background_remote_audio: &'static str,
    pub background_audio_note: &'static str,
    pub touch_explore_direct_touch: &'static str,
    pub touch_explore_isolation_note: &'static str,
    pub open_source_font_license: &'static str,
    pub open_source_font_license_hint: &'static str,
    pub brand_slogan: &'static str,
    pub curve_linear: &'static str,
    pub curve_high: &'static str,
    pub prefer_reduce_fps: &'static str,
    pub prefer_reduce_bitrate: &'static str,
    pub natural_scroll_short: &'static str,
    pub sens_preset_low: &'static str,
    pub sens_preset_std: &'static str,
    pub sens_preset_high: &'static str,
    pub dl_continue_min_note: &'static str,
    pub mic_host_receiving_suffix: &'static str,
    pub mic_cancel_start_wait: &'static str,
    pub mic_retry_enable: &'static str,
    pub retry_request_again: &'static str,
    pub open_clipboard_card: &'static str,
    pub retry_refresh_action: &'static str,
    pub retry_save_action: &'static str,
    pub relogin_action: &'static str,
    pub request_notification_perm: &'static str,
    pub view_transfer_action: &'static str,
    pub bg_transfer_continues: &'static str,
    pub disconnect_session: &'static str,
    pub direct_mode_label: &'static str,
    pub segment_password_mode_label: &'static str,
    pub segment_mode_label: &'static str,
    pub clipboard_perm_available: &'static str,
    pub no_clipboard_perm_ascii: &'static str,
    pub password_mode_short: &'static str,
    pub paste_overwrites_clipboard: &'static str,
    pub this_device_fallback: &'static str,
    pub codec_host_picks: &'static str,
    pub codec_h264_note: &'static str,
    pub codec_h265_note: &'static str,
    pub codec_av1_note: &'static str,
    pub codec_auto_note_long: &'static str,
    pub weak_fps_first: &'static str,
    pub weak_quality_first: &'static str,
    pub weak_strategy_note_long: &'static str,
    pub av_sync_label: &'static str,
    pub cinema_mode_label: &'static str,
    pub cinema_mode_note: &'static str,
    pub background_audio_label: &'static str,
    pub background_audio_keep: &'static str,
    pub background_audio_note_long: &'static str,
    pub link_copied_fallback_note: &'static str,
    pub audio_and_mic_title: &'static str,
    pub screens_and_camera_title: &'static str,
    pub no_active_session: &'static str,
    pub display_and_topology_title: &'static str,
    pub files_need_session_note: &'static str,
    pub trackpad_note_long: &'static str,
    pub accel_curve_label: &'static str,
    pub accel_linear_note: &'static str,
    pub accel_std_note: &'static str,
    pub accel_fast_note: &'static str,
    pub natural_scroll_mac_note: &'static str,
    pub trackpad_gesture_tips: &'static str,
    pub trackpad_tip_a11y: &'static str,
    pub local_keyboard_group: &'static str,
    pub secure_kb_compat_label: &'static str,
    pub secure_kb_compat_note: &'static str,
    pub connect_no_reply_end: &'static str,
    pub switch_applies_control: &'static str,
    pub viewer_ended_label: &'static str,
    pub clipboard_unwritable_long_copy: &'static str,
    pub retry_copy_label: &'static str,
}

pub const SETTINGS_ZH: SettingsText = SettingsText {
    cat_quality: "画质",
    cat_codec: "编码",
    cat_sound: "声音",
    cat_extra: "扩展",
    subpage_codec: "优先编码格式",
    subpage_weak_network: "弱网时优先降低",
    back: "返回",
    follow_screen: "跟随屏幕",
    auto: "自动",
    auto_negotiate: "自动协商",
    lossless_selected: "无损 4:4:4 已选",
    quality_tiers: "画质档位",
    lossless: "无损",
    chroma_444_truecolor: "4:4:4 真彩",
    lossless_needs_codec_page: "需在编码页开启",
    lossless_codec_hint: "开启「编码」页的 4:4:4 软解后可选无损",
    custom_bitrate: "自定义码率",
    bitrate_limit: "码率上限",
    frame_rate: "帧率",
    frame_rate_auto: "帧率 · 自动",
    limit_label: "上限",
    current_value: "当前值",
    unit_mbps: "Mbps",
    unit_fps: "FPS",
    weak_network_policy: "弱网策略",
    weak_network_reduce: "网络不佳时优先降低",
    share_settings: "分享当前设置",
    copy_link: "复制链接",
    minus_sign: "−",

    codec_auto: "自动（跟随双方）",
    codec_h264: "优先 H.264",
    codec_h265: "优先 H.265",
    codec_av1: "优先 AV1",
    codec_change_note: "修改编码偏好、10-bit 或 4:4:4 开关时，若正在观看会自动重连以更新解码器声明；未连接时保存供下次使用。",
    codec_preference_group: "编码偏好",
    decode_color_group: "解码与色彩",
    allow_10bit: "允许 10-bit 解码（H.265 Main10）",
    allow_10bit_hint: "需手机硬解支持 Main10；BT.2020/PQ 画面会映射到屏幕显示",
    software_444: "软件 4:4:4 真彩解码",
    software_444_hint: "开启后可请求无损与 4:4:4；H.264 纯 CPU 软解功耗较高",
    lossless_quality: "无损画质",
    lossless_quality_hint_on: "无损 4:4:4 传输与解码，也可在「画质」列表直接选",
    need_software_444_first: "需先开启上方「软件 4:4:4 真彩解码」",
    chroma_444_keep_tier: "4:4:4 真彩（原画质档位）",
    chroma_444_included_in_lossless: "开启无损画质时已自动包含 4:4:4",
    chroma_444_only_hint: "仅传输 4:4:4 色度，保留上方选择的画质档位",
    request_hdr: "请求 HDR 流",
    request_hdr_hint: "需被控端支持 HDR；高动态范围画面映射到本机屏幕显示",
    decoder_declaration_group: "当前配置的解码器声明",
    dec_h264_hw: "H.264 硬解",
    dec_h264_sw: "H.264 软解",
    dec_h264_444_sw: "H.264 4:4:4 软解",
    dec_hevc_main10: "HEVC Main10 10-bit",
    dec_h265_hw: "H.265 硬解",
    dec_h265_sw: "H.265 软解",
    dec_av1_hw: "AV1 硬解",
    dec_av1_sw: "AV1 软解",
    no_decoder_available: "无可用解码器",
    decoder_estimate_note: "此处按 1080p 示例尺寸估算；实际协商按当前手机屏幕尺寸过滤。",

    host_volume: "被控声音音量",
    mute_host: "静音被控端声音",
    mute_host_hint: "音量与静音立即作用于当前播放；离开会话后保留供下次使用",
    mic_panel_note: "被控端麦克风监听与手机麦克风上行在观看页「操作 → 声音」面板中实时开关。",

    clipboard_group: "剪贴板",
    clipboard_sync: "自动同步剪贴板（文字与图片）",
    clipboard_sync_hint: "关闭后仍可用下方按钮手动拉取被控端剪贴板",
    clipboard_files: "同步剪贴板文件列表",
    clipboard_files_hint: "需被控端协商 clipboard.files 并授予文件权限",
    pull_clipboard_now: "立即拉取被控端剪贴板",
    pull_clipboard_need_session: "连接会话后可手动拉取被控端剪贴板。",
    picture_tools_group: "画面工具（仅本机显示，不改远端流）",
    sharpen: "锐化增强",
    sharpen_hint: "3×3 锐化卷积，提升文字边缘清晰度",
    color_filter: "色彩滤镜",
    filter_standard: "标准",
    filter_standard_hint: "还原原色",
    filter_vivid: "鲜艳",
    filter_vivid_hint: "增强饱和与对比",
    filter_night: "夜间",
    filter_night_hint: "暖暗护眼",
    filter_mono: "黑白",
    filter_mono_hint: "纯灰度",
    filter_warm: "暖色",
    filter_warm_hint: "柔和暖色调",
    show_crosshair: "显示准星",
    show_crosshair_hint: "画面中心十字线，不发送给远端",
    show_grid: "三分网格",
    show_grid_hint: "画面三等分参考线，不发送给远端",
    storage_permissions_group: "存储与权限",
    all_files_access: "所有文件访问权限",
    permission_granted: "已授予",
    permission_not_granted: "未授予（可选）",
    browse_all_storage: "浏览全部公共存储",
    browse_all_storage_hint: "开启需要系统「所有文件访问」授权；未授权时会引导前往系统设置",
    open_system_permissions: "打开系统权限设置",

    appearance_theme: "外观主题",
    theme_system: "跟随系统",
    theme_dark: "深色",
    theme_light: "浅色",
    theme_hint: "选择应用界面的明暗外观",
    ui_language: "界面语言",
    lang_zh_cn: "简体中文",
    lang_en: "English",
    touchpad_sensitivity: "触控板灵敏度",
    touchpad_sensitivity_hint: "调整触控板指针移动与滑动的响应速度",
    natural_scroll: "自然滚动（Mac 方向）",
    scroll_direction_note: "开启后双指滑动方向与 macOS 自然滚动一致；关闭则遵循传统滚动方向。",
    background_remote_audio: "后台保留远端声音",
    background_audio_note: "切到后台时继续播放被控端声音，便于后台收听。",
    touch_explore_direct_touch: "辅助服务触摸探索下允许直接触控远端",
    touch_explore_isolation_note: "开启后触摸探索的手势将直接作用于远端画面，可能绕过本机辅助功能焦点；关闭则以本机辅助功能隔离优先。",
    open_source_font_license: "开源字体许可",
    open_source_font_license_hint: "查看内置开源字体的许可证与版权声明",
    brand_slogan: "心向彼方，振翅翱翔",
    curve_linear: "线性",
    curve_high: "高速",
    prefer_reduce_fps: "优先降低帧率",
    prefer_reduce_bitrate: "优先降低码率",
    natural_scroll_short: "自然滚动",
    sens_preset_low: "灵敏度 0.8×",
    sens_preset_std: "灵敏度 1.0×",
    sens_preset_high: "灵敏度 1.5×",
    dl_continue_min_note: "最小化后下载继续且不阻断远端触控；关闭卡片会清理未下载的文件列表",
    mic_host_receiving_suffix: " · 被控端正在接收",
    mic_cancel_start_wait: "取消麦克风开启等待",
    mic_retry_enable: "重试开启",
    retry_request_again: "重新申请",
    open_clipboard_card: "打开剪贴板卡片",
    retry_refresh_action: "重试刷新",
    retry_save_action: "重试保存",
    relogin_action: "重新登录",
    request_notification_perm: "申请通知权限",
    view_transfer_action: "查看传输",
    bg_transfer_continues: "后台传输/会话仍在继续",
    disconnect_session: "断开会话",
    direct_mode_label: "直输模式",
    segment_password_mode_label: "整段 · 密码模式",
    segment_mode_label: "整段模式",
    clipboard_perm_available: "剪贴板权限可用",
    no_clipboard_perm_ascii: "无剪贴板权限：ASCII 走按键",
    password_mode_short: "密码模式",
    paste_overwrites_clipboard: "粘贴将覆盖远端剪贴板",
    this_device_fallback: "这台设备",
    codec_host_picks: "被控端自选",
    codec_h264_note: "兼容优先",
    codec_h265_note: "码率更低",
    codec_av1_note: "高效压缩",
    codec_auto_note_long: "默认「自动」由被控端在双方都能解码的格式里挑选；指定编码会在重连后优先协商该格式。",
    weak_fps_first: "帧率优先",
    weak_quality_first: "画质优先",
    weak_strategy_note_long: "网络变差时：优先降低码率能保住流畅帧率，画面细节会波动；优先降低帧率能保住清晰度，动作流畅度会下降。",
    av_sync_label: "音画同步",
    cinema_mode_label: "影院模式",
    cinema_mode_note: "音画同步平滑优先，端到端延迟略高；实时作用于当前播放",
    background_audio_label: "后台声音",
    background_audio_keep: "后台继续播放声音",
    background_audio_note_long: "关闭时切到后台自动暂停远端声音并释放音频焦点，回前台恢复；开启时后台继续播放",
    link_copied_fallback_note: "系统剪贴板暂不可写，已在弹窗中提供完整链接供选择复制。",
    audio_and_mic_title: "声音与麦克风",
    screens_and_camera_title: "屏幕与摄像头",
    no_active_session: "当前未连接会话。",
    display_and_topology_title: "显示与拓扑",
    files_need_session_note: "当前未连接会话，请先在设备页进入文件传输。",
    trackpad_note_long: "软件触控板模式的指针手感与双指滚动方向；直接触控不受影响",
    accel_curve_label: "加速曲线",
    accel_linear_note: "指针移动速度与手指滑动严格成比例",
    accel_std_note: "慢滑精确、快滑略有加速（默认）",
    accel_fast_note: "大幅跨屏滑动更省力，最高 2× 加速",
    natural_scroll_mac_note: "关闭（默认 Windows）：手指上滑时屏幕内容向下移动；开启：内容朝手指方向移动（手指上滑、内容向上移）",
    trackpad_gesture_tips: "双指轻点右键立即触发；三指轻点开/关远端键盘；锁定的修饰键会包在画面点击上；2.5× 缩放请用「操作 → 画面缩放」按钮。",
    trackpad_tip_a11y: "触控板提示",
    local_keyboard_group: "本地键盘",
    secure_kb_compat_label: "安全键盘兼容模式",
    secure_kb_compat_note: "部分国产系统的密码安全键盘会劫持输入框：开启后改用普通文本类型接收密码（无 0x90 变体），本地掩码、禁联想与禁剪切复制保持不变",
    connect_no_reply_end: "连接在收到被控端应答前结束",
    switch_applies_control: "切换后的会话将申请远程控制权。",
    viewer_ended_label: "画面已结束",
    clipboard_unwritable_long_copy: "系统剪贴板暂不可写。请长按下方完整链接进行选择复制：",
    retry_copy_label: "重试复制",
};

pub const SETTINGS_EN: SettingsText = SettingsText {
    cat_quality: "Quality",
    cat_codec: "Codec",
    cat_sound: "Sound",
    cat_extra: "Extra",
    subpage_codec: "Preferred codec",
    subpage_weak_network: "Reduce first on weak networks",
    back: "Back",
    follow_screen: "Follow screen",
    auto: "Auto",
    auto_negotiate: "Auto-negotiated",
    lossless_selected: "Lossless 4:4:4 selected",
    quality_tiers: "Quality tier",
    lossless: "Lossless",
    chroma_444_truecolor: "4:4:4 true color",
    lossless_needs_codec_page: "Enable on the Codec tab",
    lossless_codec_hint: "Enable 4:4:4 software decoding on the Codec tab to use Lossless",
    custom_bitrate: "Custom bitrate",
    bitrate_limit: "Bitrate limit",
    frame_rate: "Frame rate",
    frame_rate_auto: "Frame rate - Auto",
    limit_label: "Limit",
    current_value: "Current",
    unit_mbps: "Mbps",
    unit_fps: "FPS",
    weak_network_policy: "Weak network policy",
    weak_network_reduce: "Reduce first when network is poor",
    share_settings: "Share current settings",
    copy_link: "Copy link",
    minus_sign: "-",

    codec_auto: "Auto (negotiated by both sides)",
    codec_h264: "Prefer H.264",
    codec_h265: "Prefer H.265",
    codec_av1: "Prefer AV1",
    codec_change_note: "Changing codec preference, 10-bit, or 4:4:4 reconnects an active session to update decoder declarations; otherwise saved for next time.",
    codec_preference_group: "Codec preference",
    decode_color_group: "Decoding and color",
    allow_10bit: "Allow 10-bit decoding (H.265 Main10)",
    allow_10bit_hint: "Requires hardware Main10 support; BT.2020/PQ is tone-mapped to the screen",
    software_444: "Software 4:4:4 true-color decoding",
    software_444_hint: "Enables Lossless and 4:4:4 requests; H.264 CPU decoding uses more power",
    lossless_quality: "Lossless quality",
    lossless_quality_hint_on: "Lossless 4:4:4 transport and decoding; also selectable in the Quality list",
    need_software_444_first: "Enable Software 4:4:4 true-color decoding above first",
    chroma_444_keep_tier: "4:4:4 true color (keep quality tier)",
    chroma_444_included_in_lossless: "4:4:4 is already included with Lossless quality",
    chroma_444_only_hint: "Transports 4:4:4 chroma only, keeping the quality tier chosen above",
    request_hdr: "Request HDR stream",
    request_hdr_hint: "Requires host HDR support; HDR is tone-mapped to this screen",
    decoder_declaration_group: "Decoder declarations for current config",
    dec_h264_hw: "H.264 hardware",
    dec_h264_sw: "H.264 software",
    dec_h264_444_sw: "H.264 4:4:4 software",
    dec_hevc_main10: "HEVC Main10 10-bit",
    dec_h265_hw: "H.265 hardware",
    dec_h265_sw: "H.265 software",
    dec_av1_hw: "AV1 hardware",
    dec_av1_sw: "AV1 software",
    no_decoder_available: "No decoder available",
    decoder_estimate_note: "Estimated at a 1080p sample size; actual negotiation filters by this phone's screen size.",

    host_volume: "Host audio volume",
    mute_host: "Mute host audio",
    mute_host_hint: "Volume and mute apply immediately and are kept for the next session",
    mic_panel_note: "Host microphone listening and phone microphone uplink toggle live in Viewer > Actions > Sound.",

    clipboard_group: "Clipboard",
    clipboard_sync: "Auto-sync clipboard (text and images)",
    clipboard_sync_hint: "When off, use the button below to pull the host clipboard manually",
    clipboard_files: "Sync clipboard file list",
    clipboard_files_hint: "Requires host clipboard.files negotiation and file permission",
    pull_clipboard_now: "Pull host clipboard now",
    pull_clipboard_need_session: "Connect to a session to pull the host clipboard manually.",
    picture_tools_group: "Picture tools (local display only, does not alter the remote stream)",
    sharpen: "Sharpen",
    sharpen_hint: "3x3 sharpening convolution for crisper text edges",
    color_filter: "Color filter",
    filter_standard: "Standard",
    filter_standard_hint: "Original colors",
    filter_vivid: "Vivid",
    filter_vivid_hint: "Boost saturation and contrast",
    filter_night: "Night",
    filter_night_hint: "Warm and dim for eye comfort",
    filter_mono: "Grayscale",
    filter_mono_hint: "Pure grayscale",
    filter_warm: "Warm",
    filter_warm_hint: "Soft warm tone",
    show_crosshair: "Show crosshair",
    show_crosshair_hint: "Center crosshair on local view only; not sent to the host",
    show_grid: "Rule-of-thirds grid",
    show_grid_hint: "Thirds guide lines on local view only; not sent to the host",
    storage_permissions_group: "Storage and permissions",
    all_files_access: "All files access",
    permission_granted: "Granted",
    permission_not_granted: "Not granted (optional)",
    browse_all_storage: "Browse all shared storage",
    browse_all_storage_hint: "Requires system All files access; if missing, opens system settings",
    open_system_permissions: "Open system permission settings",

    appearance_theme: "Appearance theme",
    theme_system: "Follow system",
    theme_dark: "Dark",
    theme_light: "Light",
    theme_hint: "Choose light, dark, or system-matched app appearance",
    ui_language: "Interface language",
    lang_zh_cn: "Simplified Chinese",
    lang_en: "English",
    touchpad_sensitivity: "Touchpad sensitivity",
    touchpad_sensitivity_hint: "Adjust how quickly the pointer responds to touchpad movement",
    natural_scroll: "Natural scrolling (Mac direction)",
    scroll_direction_note: "When on, two-finger scrolling matches macOS natural scrolling; otherwise uses traditional direction.",
    background_remote_audio: "Keep remote audio in background",
    background_audio_note: "Keep playing remote audio when the app goes to the background.",
    touch_explore_direct_touch: "Allow direct remote touch during accessibility touch exploration",
    touch_explore_isolation_note: "When on, touch exploration gestures go directly to the remote screen and may bypass local accessibility focus; when off, local accessibility isolation takes priority.",
    open_source_font_license: "Open-source font license",
    open_source_font_license_hint: "View license and copyright notices for bundled open-source fonts",
    brand_slogan: "Soar toward your far shore",
    curve_linear: "Linear",
    curve_high: "High speed",
    prefer_reduce_fps: "Prefer lowering frame rate",
    prefer_reduce_bitrate: "Prefer lowering bitrate",
    natural_scroll_short: "Natural scroll",
    sens_preset_low: "Sensitivity 0.8x",
    sens_preset_std: "Sensitivity 1.0x",
    sens_preset_high: "Sensitivity 1.5x",
    dl_continue_min_note: "Downloads continue in background without blocking touch; closing the card clears undownloaded files",
    mic_host_receiving_suffix: " - host receiving",
    mic_cancel_start_wait: "Cancel microphone start wait",
    mic_retry_enable: "Retry enabling",
    retry_request_again: "Request again",
    open_clipboard_card: "Open clipboard card",
    retry_refresh_action: "Retry refresh",
    retry_save_action: "Retry save",
    relogin_action: "Sign in again",
    request_notification_perm: "Request notification permission",
    view_transfer_action: "View transfers",
    bg_transfer_continues: "Background transfer/session continues",
    disconnect_session: "Disconnect session",
    direct_mode_label: "Direct input mode",
    segment_password_mode_label: "Segment - password mode",
    segment_mode_label: "Segment input mode",
    clipboard_perm_available: "Clipboard permission available",
    no_clipboard_perm_ascii: "No clipboard permission: ASCII via key events",
    password_mode_short: "Password mode",
    paste_overwrites_clipboard: "Pasting overwrites the host clipboard",
    this_device_fallback: "This device",
    codec_host_picks: "Host chooses",
    codec_h264_note: "Compatibility first",
    codec_h265_note: "Lower bitrate",
    codec_av1_note: "Efficient compression",
    codec_auto_note_long: "Auto lets the host pick a format both sides can decode; a specific codec is negotiated first after reconnect.",
    weak_fps_first: "Frame rate first",
    weak_quality_first: "Quality first",
    weak_strategy_note_long: "On a poor network: lowering bitrate first keeps frame rate smooth with variable detail; lowering frame rate first keeps clarity with less motion smoothness.",
    av_sync_label: "A/V sync",
    cinema_mode_label: "Cinema mode",
    cinema_mode_note: "Prioritizes smooth A/V sync with slightly higher end-to-end latency; applies to current playback live",
    background_audio_label: "Background audio",
    background_audio_keep: "Keep playing audio in background",
    background_audio_note_long: "When off, remote audio pauses in background and releases audio focus, resuming on foreground; when on, audio keeps playing",
    link_copied_fallback_note: "System clipboard is not writable right now; full link is shown in a dialog for manual copy.",
    audio_and_mic_title: "Sound and microphone",
    screens_and_camera_title: "Screens and camera",
    no_active_session: "No active session.",
    display_and_topology_title: "Display and topology",
    files_need_session_note: "Not connected. Open file transfer from the devices page first.",
    trackpad_note_long: "Pointer feel and two-finger scroll direction for software trackpad mode; direct touch is unaffected",
    accel_curve_label: "Acceleration curve",
    accel_linear_note: "Pointer movement is strictly proportional to finger movement",
    accel_std_note: "Precise slow movement with slight fast-move boost (default)",
    accel_fast_note: "Easier long cross-screen swipes with up to 2x acceleration",
    natural_scroll_mac_note: "Off (Windows default): content moves down when finger swipes up. On: content follows finger direction.",
    trackpad_gesture_tips: "Two-finger tap triggers right-click; three-finger tap toggles remote keyboard; latched modifiers wrap taps; use Operations > Zoom for 2.5x.",
    trackpad_tip_a11y: "Trackpad tip",
    local_keyboard_group: "Local keyboard",
    secure_kb_compat_label: "Secure keyboard compatibility",
    secure_kb_compat_note: "Some OEM password keyboards hijack input fields: uses plain text type without 0x90 variant while keeping local masking and no suggestions/copy.",
    connect_no_reply_end: "Connection ended before host reply",
    switch_applies_control: "The switched session will request remote control.",
    viewer_ended_label: "Picture ended",
    clipboard_unwritable_long_copy: "System clipboard is not writable. Long-press the full link below to select and copy:",
    retry_copy_label: "Retry copy",
};

pub fn settings_t(lang: Lang) -> &'static SettingsText {
    match lang {
        Lang::Zh => &SETTINGS_ZH,
        Lang::En => &SETTINGS_EN,
    }
}

/// Localized label for a codec choice code: `auto`, `h264`, `hevc`/`h265`, `av1`.
pub fn codec_choice_label(lang: Lang, codec_code: &str) -> &'static str {
    let t = settings_t(lang);
    match codec_code {
        "h264" => t.codec_h264,
        "hevc" | "h265" => t.codec_h265,
        "av1" => t.codec_av1,
        _ => t.codec_auto,
    }
}

/// Label and hint for color filter code `0..=4` (unknown codes use Standard).
pub fn color_filter_text(lang: Lang, filter_code: u8) -> (&'static str, &'static str) {
    let t = settings_t(lang);
    match filter_code {
        1 => (t.filter_vivid, t.filter_vivid_hint),
        2 => (t.filter_night, t.filter_night_hint),
        3 => (t.filter_mono, t.filter_mono_hint),
        4 => (t.filter_warm, t.filter_warm_hint),
        _ => (t.filter_standard, t.filter_standard_hint),
    }
}

/// Label for an ASCII decoder declaration code, or `None` for unknown codes.
/// Codes: `h264_hw`, `h264_sw`, `h264_444_sw`, `hevc_main10`, `hevc_hw`/`h265_hw`,
/// `hevc_sw`/`h265_sw`, `av1_hw`, `av1_sw`.
pub fn decoder_kind_label(lang: Lang, decoder_code: &str) -> Option<&'static str> {
    let t = settings_t(lang);
    match decoder_code {
        "h264_hw" => Some(t.dec_h264_hw),
        "h264_sw" => Some(t.dec_h264_sw),
        "h264_444_sw" => Some(t.dec_h264_444_sw),
        "hevc_main10" => Some(t.dec_hevc_main10),
        "hevc_hw" | "h265_hw" => Some(t.dec_h265_hw),
        "hevc_sw" | "h265_sw" => Some(t.dec_h265_sw),
        "av1_hw" => Some(t.dec_av1_hw),
        "av1_sw" => Some(t.dec_av1_sw),
        _ => None,
    }
}

pub fn fmt_bitrate_limit_title(lang: Lang, mbps: u32) -> String {
    match lang {
        Lang::Zh => format!("码率上限 · {mbps} Mbps"),
        Lang::En => format!("Bitrate limit - {mbps} Mbps"),
    }
}

pub fn fmt_bitrate_max_note(lang: Lang, max_mbps: u32) -> String {
    match lang {
        Lang::Zh => format!("最高 {max_mbps} Mbps"),
        Lang::En => format!("Up to {max_mbps} Mbps"),
    }
}

pub fn fmt_bitrate_mbps(lang: Lang, mbps: u32) -> String {
    match lang {
        Lang::Zh => format!("{mbps} Mbps"),
        Lang::En => format!("{mbps} Mbps"),
    }
}

pub fn fmt_host_encoding_tier(lang: Lang, tier: &str) -> String {
    match lang {
        Lang::Zh => format!("被控端在做「{tier}」"),
        Lang::En => format!("Host is encoding \"{tier}\""),
    }
}

pub fn fmt_host_sending_fps(lang: Lang, fps: u32) -> String {
    match lang {
        Lang::Zh => format!("被控端在发 {fps} FPS"),
        Lang::En => format!("Host is sending {fps} FPS"),
    }
}

pub fn fmt_frame_rate_fps(lang: Lang, fps: u32) -> String {
    match lang {
        Lang::Zh => format!("帧率 · {fps} FPS"),
        Lang::En => format!("Frame rate - {fps} FPS"),
    }
}

/// Formats a numeric rate with a unit such as `"Mbps"` or `"FPS"`.
pub fn fmt_rate_value(lang: Lang, value: u32, unit: &str) -> String {
    match lang {
        Lang::Zh => format!("{value} {unit}"),
        Lang::En => format!("{value} {unit}"),
    }
}

/// Strings for display topology, screen picker, virtual/super screens, and
/// camera controls on `display_ui.rs`.
#[derive(Clone, Copy, Debug)]
pub struct DisplayText {
    // DisplayKind labels (by ASCII kind code, never matched on text).
    pub kind_physical: &'static str,
    pub kind_virtual: &'static str,
    pub kind_exclusive: &'static str,
    pub kind_fallback: &'static str,
    pub kind_foreign: &'static str,
    pub kind_camera: &'static str,

    // Badges and common small buttons.
    pub primary_chip: &'static str,
    pub current_chip: &'static str,
    pub switching: &'static str,
    pub switching_ellipsis: &'static str,
    pub cancel: &'static str,
    pub close_notice: &'static str,

    // Screen and camera picker (watch / PiP).
    pub screens_section: &'static str,
    pub no_screens_reported: &'static str,
    pub pip_short: &'static str,
    pub pip_close_short: &'static str,
    pub watch: &'static str,
    pub watch_camera: &'static str,
    pub open_pip: &'static str,
    pub close_pip: &'static str,
    pub set_pip: &'static str,
    pub stop_pip: &'static str,
    pub picture_in_picture: &'static str,
    pub no_cameras_reported: &'static str,

    // Topology banner, virtual screens, super screen.
    pub topology_switching_default: &'static str,
    pub virtual_screens_section: &'static str,
    pub new_virtual_screen: &'static str,
    pub width_minus: &'static str,
    pub width_plus: &'static str,
    pub height_minus: &'static str,
    pub height_plus: &'static str,
    pub create_virtual_screen: &'static str,
    pub no_removable_virtual_screens: &'static str,
    pub remove_virtual_screen_title: &'static str,
    pub super_screen_section: &'static str,
    pub super_screen_note: &'static str,
    pub exit_super_screen: &'static str,
    pub super_screen_unsupported_state: &'static str,
    pub super_screen_dpi: &'static str,
    pub scale_minus: &'static str,
    pub scale_plus: &'static str,
    pub virtual_unavailable_generic: &'static str,

    // Per-screen display settings, resolution, DPI, apply status.
    pub display_settings_section: &'static str,
    pub no_configurable_displays: &'static str,
    pub current_screen_section: &'static str,
    pub display_capability_unavailable_banner: &'static str,
    pub hdr_on: &'static str,
    pub hdr_supported: &'static str,
    pub resolution_section: &'static str,
    pub keep_current: &'static str,
    pub selected_label: &'static str,
    pub gray_resolution_needs_super: &'static str,
    pub apply_resolution: &'static str,
    pub apply_resolution_super: &'static str,
    pub original_resolution: &'static str,
    pub dpi_section: &'static str,
    pub dpi_not_reported: &'static str,
    pub dpi_capability_unavailable: &'static str,
    pub dpi_not_in_supported_list: &'static str,
    pub apply_dpi: &'static str,
    pub apply_status_section: &'static str,
    pub waiting_host_confirm: &'static str,
    pub stop_waiting: &'static str,

    // Camera selector, parameters, and picture adjustments.
    pub camera_controls_section: &'static str,
    pub camera_video_source_only: &'static str,
    pub open_video: &'static str,
    pub open_camera: &'static str,
    pub close_video: &'static str,
    pub close_camera: &'static str,
    pub picture_and_params_section: &'static str,
    pub params_saved_local: &'static str,
    pub params_session_custom: &'static str,
    pub params_owner_default: &'static str,
    pub restore_default: &'static str,
    pub no_camera_adjustments: &'static str,
    pub camera_automatic: &'static str,
    pub camera_mirror: &'static str,
    pub camera_rotation: &'static str,
    pub camera_mode: &'static str,
    pub camera_adjustments: &'static str,
    pub camera_color: &'static str,
    pub brightness: &'static str,
    pub contrast: &'static str,
    pub hue: &'static str,
    pub saturation: &'static str,
    pub sharpness: &'static str,
    pub gamma: &'static str,
    pub white_balance: &'static str,
    pub backlight: &'static str,
    pub gain: &'static str,
    pub anti_flicker: &'static str,
    pub exposure: &'static str,
    pub focus: &'static str,
    pub zoom: &'static str,

    // Unavailable reasons (selected by ASCII reason code).
    pub reason_generic_unavailable: &'static str,
    pub reason_watch_only: &'static str,
    pub reason_need_session: &'static str,
    pub reason_no_virtual_support: &'static str,
    pub reason_in_super_screen: &'static str,
    pub reason_display_limit: &'static str,
    pub reason_virtual_limit: &'static str,
    pub reason_no_video_track: &'static str,
    pub reason_not_ready: &'static str,
    pub reason_busy: &'static str,
    pub cam_err_in_use: &'static str,
    pub cam_err_privacy_denied: &'static str,
    pub cam_err_not_found: &'static str,
    pub cam_err_removed: &'static str,
    pub cam_err_no_mode: &'static str,
    pub cam_err_open_failed: &'static str,
    pub cam_err_read_failed: &'static str,
    pub cam_err_not_allowed: &'static str,
    pub hdr_enabled_suffix: &'static str,
    pub hdr_supported_suffix: &'static str,
}

pub const DISPLAY_ZH: DisplayText = DisplayText {
    kind_physical: "物理屏",
    kind_virtual: "虚拟屏",
    kind_exclusive: "超级屏",
    kind_fallback: "兼容屏",
    kind_foreign: "外部虚拟屏",
    kind_camera: "摄像头",

    primary_chip: "主屏",
    current_chip: "当前",
    switching: "切换中",
    switching_ellipsis: "切换中…",
    cancel: "取消",
    close_notice: "关闭提示",

    screens_section: "屏幕",
    no_screens_reported: "被控端未报告可用屏幕",
    pip_short: "小窗",
    pip_close_short: "关小窗",
    watch: "观看",
    watch_camera: "观看摄像头",
    open_pip: "开启小窗",
    close_pip: "关闭小窗",
    set_pip: "设为画中画",
    stop_pip: "停止画中画",
    picture_in_picture: "画中画",
    no_cameras_reported: "被控端未报告摄像头",

    topology_switching_default: "正在切换显示拓扑…",
    virtual_screens_section: "虚拟屏幕",
    new_virtual_screen: "新建虚拟屏幕",
    width_minus: "宽 −",
    width_plus: "宽 +",
    height_minus: "高 −",
    height_plus: "高 +",
    create_virtual_screen: "创建虚拟屏幕",
    no_removable_virtual_screens: "当前没有可移除的虚拟屏幕",
    remove_virtual_screen_title: "移除虚拟屏幕",
    super_screen_section: "超级屏",
    super_screen_note: "超级屏用一块大尺寸虚拟屏替换桌面，切换期间画面会短暂中断并影响所有观看者。",
    exit_super_screen: "退出超级屏",
    super_screen_unsupported_state: "当前状态不支持进入或退出超级屏",
    super_screen_dpi: "超级屏缩放（DPI）",
    scale_minus: "缩放 −",
    scale_plus: "缩放 +",
    virtual_unavailable_generic: "虚拟屏不可用",

    display_settings_section: "显示设置",
    no_configurable_displays: "被控端未报告可设置的显示器（摄像头画面请使用摄像头控制）",
    current_screen_section: "当前屏幕",
    display_capability_unavailable_banner: "被控端显示设置能力或权限不可用：无法直接修改分辨率或 DPI，请检查被控端权限与平台支持（下方允许的拓扑操作仍可用）。",
    hdr_on: "HDR 开启",
    hdr_supported: "支持 HDR",
    resolution_section: "分辨率",
    keep_current: "保持当前",
    selected_label: "已选择",
    gray_resolution_needs_super: "灰色分辨率需超级屏转换，当前转换能力不可用。",
    apply_resolution: "应用分辨率",
    apply_resolution_super: "应用分辨率（超级屏）",
    original_resolution: "原始分辨率",
    dpi_section: "DPI 缩放",
    dpi_not_reported: "被控端未报告可用缩放比例",
    dpi_capability_unavailable: "被控端未开放 DPI 缩放能力（需要 display.config 支持与显示权限）。",
    dpi_not_in_supported_list: "所选比例不在被控端支持列表内，请选择列表中的百分比。",
    apply_dpi: "应用 DPI",
    apply_status_section: "应用状态",
    waiting_host_confirm: "正在等待被控端确认…",
    stop_waiting: "停止等待",

    camera_controls_section: "摄像头控制",
    camera_video_source_only: "被控端仅报告了摄像头画面源，详细参数不可用。",
    open_video: "打开画面",
    open_camera: "打开摄像头",
    close_video: "关闭画面",
    close_camera: "关闭摄像头",
    picture_and_params_section: "画面与参数",
    params_saved_local: "已为本设备保存自定义参数（观看时自动使用）。",
    params_session_custom: "正在使用本会话自定义参数。",
    params_owner_default: "正在使用主人的默认参数。",
    restore_default: "恢复默认",
    no_camera_adjustments: "该摄像头未报告画面调节项",
    camera_automatic: "自动",
    camera_mirror: "镜像",
    camera_rotation: "旋转",
    camera_mode: "分辨率与帧率",
    camera_adjustments: "画面调整",
    camera_color: "色彩",
    brightness: "亮度",
    contrast: "对比度",
    hue: "色调",
    saturation: "饱和度",
    sharpness: "清晰度",
    gamma: "伽马",
    white_balance: "白平衡",
    backlight: "逆光补偿",
    gain: "增益",
    anti_flicker: "防闪烁",
    exposure: "曝光",
    focus: "对焦",
    zoom: "变焦",

    reason_generic_unavailable: "当前不可用",
    reason_watch_only: "仅观看模式不可用",
    reason_need_session: "需要会话连接",
    reason_no_virtual_support: "对端未开放虚拟屏",
    reason_in_super_screen: "超级屏中不可用",
    reason_display_limit: "最多支持 5 个显示器",
    reason_virtual_limit: "最多支持 3 个虚拟屏",
    reason_no_video_track: "无可用视频轨道",
    reason_not_ready: "会话尚未就绪",
    reason_busy: "正在切换显示，请稍候",
    cam_err_in_use: "摄像头正被其他程序使用",
    cam_err_privacy_denied: "Windows 不允许桌面程序使用摄像头（设置 → 隐私和安全性 → 摄像头）",
    cam_err_not_found: "找不到这个摄像头",
    cam_err_removed: "摄像头已断开",
    cam_err_no_mode: "摄像头没有可用的画面格式",
    cam_err_open_failed: "无法打开摄像头",
    cam_err_read_failed: "读取摄像头画面失败",
    cam_err_not_allowed: "对方未允许查看摄像头",
    hdr_enabled_suffix: " · HDR 开启",
    hdr_supported_suffix: " · 支持 HDR",
};

pub const DISPLAY_EN: DisplayText = DisplayText {
    kind_physical: "Physical",
    kind_virtual: "Virtual",
    kind_exclusive: "Super screen",
    kind_fallback: "Compatibility",
    kind_foreign: "External virtual",
    kind_camera: "Camera",

    primary_chip: "Primary",
    current_chip: "Current",
    switching: "Switching",
    switching_ellipsis: "Switching...",
    cancel: "Cancel",
    close_notice: "Dismiss",

    screens_section: "Screens",
    no_screens_reported: "The host reported no available screens",
    pip_short: "PiP",
    pip_close_short: "Close PiP",
    watch: "Watch",
    watch_camera: "Watch camera",
    open_pip: "Open PiP",
    close_pip: "Close PiP",
    set_pip: "Set as picture-in-picture",
    stop_pip: "Stop picture-in-picture",
    picture_in_picture: "Picture in picture",
    no_cameras_reported: "The host reported no cameras",

    topology_switching_default: "Switching display topology...",
    virtual_screens_section: "Virtual screens",
    new_virtual_screen: "New virtual screen",
    width_minus: "Width -",
    width_plus: "Width +",
    height_minus: "Height -",
    height_plus: "Height +",
    create_virtual_screen: "Create virtual screen",
    no_removable_virtual_screens: "No virtual screens to remove right now",
    remove_virtual_screen_title: "Remove virtual screen",
    super_screen_section: "Super screen",
    super_screen_note: "Super screen replaces the desktop with one large virtual screen; switching briefly interrupts video for all viewers.",
    exit_super_screen: "Exit super screen",
    super_screen_unsupported_state: "Cannot enter or exit super screen in the current state",
    super_screen_dpi: "Super screen scale (DPI)",
    scale_minus: "Scale -",
    scale_plus: "Scale +",
    virtual_unavailable_generic: "Virtual screens unavailable",

    display_settings_section: "Display settings",
    no_configurable_displays: "The host reported no configurable displays (use camera controls for camera streams)",
    current_screen_section: "Current screen",
    display_capability_unavailable_banner: "Display settings capability or permission is unavailable on the host: cannot change resolution or DPI directly. Check host permissions and platform support (allowed topology actions below still work).",
    hdr_on: "HDR on",
    hdr_supported: "HDR supported",
    resolution_section: "Resolution",
    keep_current: "Keep current",
    selected_label: "Selected",
    gray_resolution_needs_super: "Grayed-out resolutions require super screen conversion, which is currently unavailable.",
    apply_resolution: "Apply resolution",
    apply_resolution_super: "Apply resolution (super screen)",
    original_resolution: "Original resolution",
    dpi_section: "DPI scale",
    dpi_not_reported: "The host reported no available scale factors",
    dpi_capability_unavailable: "The host does not allow DPI scaling (requires display.config support and display permission).",
    dpi_not_in_supported_list: "The selected scale is not in the host's supported list; choose a listed percentage.",
    apply_dpi: "Apply DPI",
    apply_status_section: "Apply status",
    waiting_host_confirm: "Waiting for host confirmation...",
    stop_waiting: "Stop waiting",

    camera_controls_section: "Camera controls",
    camera_video_source_only: "The host only reported camera video sources; detailed parameters are unavailable.",
    open_video: "Open video",
    open_camera: "Open camera",
    close_video: "Close video",
    close_camera: "Close camera",
    picture_and_params_section: "Picture and parameters",
    params_saved_local: "Custom parameters saved on this device (applied automatically when watching).",
    params_session_custom: "Using custom parameters for this session.",
    params_owner_default: "Using the owner's default parameters.",
    restore_default: "Reset",
    no_camera_adjustments: "This camera reported no picture adjustments",
    camera_automatic: "Auto",
    camera_mirror: "Mirror",
    camera_rotation: "Rotation",
    camera_mode: "Resolution and frame rate",
    camera_adjustments: "Picture adjustments",
    camera_color: "Color",
    brightness: "Brightness",
    contrast: "Contrast",
    hue: "Hue",
    saturation: "Saturation",
    sharpness: "Sharpness",
    gamma: "Gamma",
    white_balance: "White balance",
    backlight: "Backlight compensation",
    gain: "Gain",
    anti_flicker: "Anti-flicker",
    exposure: "Exposure",
    focus: "Focus",
    zoom: "Zoom",

    reason_generic_unavailable: "Currently unavailable",
    reason_watch_only: "Unavailable in view-only mode",
    reason_need_session: "Requires a session connection",
    reason_no_virtual_support: "The host doesn't offer virtual screens",
    reason_in_super_screen: "Not available in super screen",
    reason_display_limit: "Up to 5 displays",
    reason_virtual_limit: "Up to 3 virtual screens",
    reason_no_video_track: "No video track available",
    reason_not_ready: "Session is not ready yet",
    reason_busy: "Display switch in progress, please wait",
    cam_err_in_use: "The camera is in use by another app",
    cam_err_privacy_denied: "Windows doesn't let desktop apps use the camera (Settings -> Privacy & security -> Camera)",
    cam_err_not_found: "Camera not found",
    cam_err_removed: "The camera was disconnected",
    cam_err_no_mode: "The camera offers no usable picture format",
    cam_err_open_failed: "Couldn't open the camera",
    cam_err_read_failed: "Couldn't read from the camera",
    cam_err_not_allowed: "The device doesn't allow viewing its cameras",
    hdr_enabled_suffix: " - HDR on",
    hdr_supported_suffix: " - HDR supported",
};

pub fn display_t(lang: Lang) -> &'static DisplayText {
    match lang {
        Lang::Zh => &DISPLAY_ZH,
        Lang::En => &DISPLAY_EN,
    }
}

/// Localized `DisplayKind` label for ASCII codes `physical`, `virtual`,
/// `exclusive`, `fallback`, `foreign`, `camera` (`""` for unknown codes).
pub fn display_kind_label(lang: Lang, kind_code: &str) -> &'static str {
    let t = display_t(lang);
    match kind_code {
        "physical" => t.kind_physical,
        "virtual" => t.kind_virtual,
        "exclusive" => t.kind_exclusive,
        "fallback" => t.kind_fallback,
        "foreign" => t.kind_foreign,
        "camera" => t.kind_camera,
        _ => "",
    }
}

/// Localized camera `Control` label for ASCII codes matching the parameter
/// names (`brightness`, `contrast`, `hue`, `saturation`, `sharpness`, `gamma`,
/// `white_balance`, `backlight`, `gain`, `anti_flicker`, `exposure`, `focus`,
/// `zoom`; `""` for unknown codes).
pub fn camera_control_label(lang: Lang, control_code: &str) -> &'static str {
    let t = display_t(lang);
    match control_code {
        "brightness" => t.brightness,
        "contrast" => t.contrast,
        "hue" => t.hue,
        "saturation" => t.saturation,
        "sharpness" => t.sharpness,
        "gamma" => t.gamma,
        "white_balance" => t.white_balance,
        "backlight" | "backlight_compensation" => t.backlight,
        "gain" => t.gain,
        "anti_flicker" | "power_line_frequency" => t.anti_flicker,
        "exposure" => t.exposure,
        "focus" => t.focus,
        "zoom" => t.zoom,
        _ => "",
    }
}

/// Maps an ASCII reason code (never Chinese display text) to a user-facing
/// reason string. Unknown non-empty codes get `reason_generic_unavailable`;
/// empty code returns `""`.
///
/// Topology codes: `virtual_unsupported`/`no_virtual_support`,
/// `in_super_screen`, `display_limit`, `virtual_limit`, `no_video_track`.
/// Session/UI codes: `watch_only`, `no_session`/`need_session`, `not_ready`,
/// `busy`/`switching`. Camera codes: `cam_in_use`, `cam_privacy_denied`,
/// `cam_not_found`, `cam_removed`, `cam_no_mode`, `cam_open_failed`,
/// `cam_read_failed`, `cam_not_allowed`.
pub fn display_unavailable_reason(lang: Lang, reason_code: &str) -> &'static str {
    let t = display_t(lang);
    match reason_code {
        "" => "",
        "watch_only" => t.reason_watch_only,
        "no_session" | "need_session" => t.reason_need_session,
        "virtual_unsupported" | "no_virtual_support" => t.reason_no_virtual_support,
        "in_super_screen" => t.reason_in_super_screen,
        "display_limit" => t.reason_display_limit,
        "virtual_limit" => t.reason_virtual_limit,
        "no_video_track" => t.reason_no_video_track,
        "not_ready" => t.reason_not_ready,
        "busy" | "switching" => t.reason_busy,
        "cam_in_use" => t.cam_err_in_use,
        "cam_privacy_denied" => t.cam_err_privacy_denied,
        "cam_not_found" => t.cam_err_not_found,
        "cam_removed" => t.cam_err_removed,
        "cam_no_mode" => t.cam_err_no_mode,
        "cam_open_failed" => t.cam_err_open_failed,
        "cam_read_failed" => t.cam_err_read_failed,
        "cam_not_allowed" => t.cam_err_not_allowed,
        _ => t.reason_generic_unavailable,
    }
}

pub fn fmt_default_camera_name(lang: Lang, id: i32) -> String {
    match lang {
        Lang::Zh => format!("摄像头 {id}"),
        Lang::En => format!("Camera {id}"),
    }
}

/// Default screen label from an already-resolved kind label and numeric id.
pub fn fmt_screen_default_name(lang: Lang, kind_label: &str, id: i32) -> String {
    match lang {
        Lang::Zh => format!("{kind_label} {id}"),
        Lang::En => format!("{kind_label} {id}"),
    }
}

pub fn fmt_primary_short_label(lang: Lang, base: &str) -> String {
    match lang {
        Lang::Zh => format!("{base}·主"),
        Lang::En => format!("{base} (Primary)"),
    }
}

pub fn fmt_resolution_wh(lang: Lang, w: u32, h: u32) -> String {
    match lang {
        Lang::Zh => format!("{w} × {h}"),
        Lang::En => format!("{w}x{h}"),
    }
}

pub fn fmt_custom_size_note(lang: Lang, w: u32, h: u32) -> String {
    match lang {
        Lang::Zh => format!("自定义尺寸：{w} × {h}（用于新建 / 进入超级屏）"),
        Lang::En => format!("Custom size: {w} x {h} (for new virtual screen / super screen)"),
    }
}

pub fn fmt_confirm_remove(lang: Lang, title: &str) -> String {
    match lang {
        Lang::Zh => format!("确认移除 {title}？"),
        Lang::En => format!("Confirm remove {title}?"),
    }
}

pub fn fmt_remove_named(lang: Lang, title: &str) -> String {
    match lang {
        Lang::Zh => format!("移除 {title}"),
        Lang::En => format!("Remove {title}"),
    }
}

pub fn fmt_enter_super_screen(lang: Lang, w: u32, h: u32) -> String {
    match lang {
        Lang::Zh => format!("进入超级屏（{w}×{h}）"),
        Lang::En => format!("Enter super screen ({w}x{h})"),
    }
}

pub fn fmt_super_screen_dpi_value(lang: Lang, dpi: u32) -> String {
    match lang {
        Lang::Zh => format!("进入超级屏缩放：{dpi}%"),
        Lang::En => format!("Super screen scale on enter: {dpi}%"),
    }
}

pub fn fmt_screen_detail_refresh(lang: Lang, kind_label: &str, hz: u32, dpi_pct: u32) -> String {
    match lang {
        Lang::Zh => format!("{kind_label} · {hz} Hz · DPI {dpi_pct}%"),
        Lang::En => format!("{kind_label} - {hz} Hz - DPI {dpi_pct}%"),
    }
}

pub fn fmt_screen_detail_no_refresh(lang: Lang, kind_label: &str, dpi_pct: u32) -> String {
    match lang {
        Lang::Zh => format!("{kind_label} · DPI {dpi_pct}%"),
        Lang::En => format!("{kind_label} - DPI {dpi_pct}%"),
    }
}

pub fn fmt_camera_resolution_detail(lang: Lang, w: u32, h: u32, id: i32) -> String {
    match lang {
        Lang::Zh => format!("{w} × {h} · ID {id}"),
        Lang::En => format!("{w}x{h} - ID {id}"),
    }
}

pub fn fmt_camera_mode_label(lang: Lang, w: u32, h: u32, fps: u32) -> String {
    match lang {
        Lang::Zh => format!("{w}×{h} · {fps} 帧"),
        Lang::En => format!("{w}x{h} - {fps} fps"),
    }
}

pub fn fmt_camera_chosen_by(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("正在使用 {name} 的设置"),
        Lang::En => format!("Using {name}'s settings"),
    }
}

pub fn fmt_camera_current_mode(lang: Lang, mode_text: &str) -> String {
    match lang {
        Lang::Zh => format!("当前模式：{mode_text}"),
        Lang::En => format!("Current mode: {mode_text}"),
    }
}

pub fn fmt_camera_auto_value(lang: Lang, value: i32) -> String {
    match lang {
        Lang::Zh => format!("{value} · 自动"),
        Lang::En => format!("{value} - Auto"),
    }
}

pub fn fmt_rotation_degrees(lang: Lang, degrees: u32) -> String {
    match lang {
        Lang::Zh => format!("{degrees}°"),
        Lang::En => format!("{degrees} deg"),
    }
}

pub fn fmt_screen_info_line(lang: Lang, kind_label: &str, w: u32, h: u32, dpi_pct: u32) -> String {
    match lang {
        Lang::Zh => format!("{kind_label} · 当前 {w} × {h} · DPI {dpi_pct}%"),
        Lang::En => format!("{kind_label} - Current {w} x {h} - DPI {dpi_pct}%"),
    }
}

pub fn fmt_recommended_dpi(lang: Lang, dpi_pct: u32) -> String {
    match lang {
        Lang::Zh => format!("（推荐 {dpi_pct}%）"),
        Lang::En => format!(" (Recommended {dpi_pct}%)"),
    }
}

/// Generic labels and status words passed into shared controls in
/// `ui/controls.rs` (`status_dot`, `status_color`, `detail_row`, `id_row`,
/// `nav_row`, `segmented`, `chip`, `back_button`, `empty_state`).
/// Login-specific copy belongs to `login_strings.rs` and is not repeated here.
#[derive(Clone, Copy, Debug)]
pub struct ControlsText {
    pub online: &'static str,
    pub offline: &'static str,
    pub last_online: &'static str,
    pub last_offline: &'static str,
    pub on: &'static str,
    pub off: &'static str,
    pub enable: &'static str,
    pub disable: &'static str,
    pub enabled: &'static str,
    pub disabled: &'static str,
    pub available: &'static str,
    pub unavailable: &'static str,
    pub reconnecting: &'static str,
    pub connecting: &'static str,
    pub disconnect: &'static str,
    pub disconnected: &'static str,
    pub connected: &'static str,
    pub status: &'static str,
    pub version: &'static str,
    pub note: &'static str,
    pub detail: &'static str,
    pub name: &'static str,
    pub type_label: &'static str,
    pub value: &'static str,
    pub default_label: &'static str,
    pub confirm: &'static str,
    pub cancel: &'static str,
    pub ok: &'static str,
    pub save: &'static str,
    pub close: &'static str,
    pub back: &'static str,
    pub more: &'static str,
    pub copy: &'static str,
    pub retry: &'static str,
    pub loading: &'static str,
    pub none: &'static str,
    pub unknown: &'static str,
    pub show_password: &'static str,
    pub hide_password: &'static str,
}

pub const CONTROLS_ZH: ControlsText = ControlsText {
    online: "在线",
    offline: "离线",
    last_online: "上次在线",
    last_offline: "上次离线",
    on: "开启",
    off: "关闭",
    enable: "启用",
    disable: "停用",
    enabled: "已启用",
    disabled: "已停用",
    available: "可用",
    unavailable: "不可用",
    reconnecting: "重连中",
    connecting: "连接中",
    disconnect: "断开",
    disconnected: "已断开",
    connected: "已连接",
    status: "状态",
    version: "版本",
    note: "备注",
    detail: "详情",
    name: "名称",
    type_label: "类型",
    value: "数值",
    default_label: "默认",
    confirm: "确认",
    cancel: "取消",
    ok: "确定",
    save: "保存",
    close: "关闭",
    back: "返回",
    more: "更多",
    copy: "复制",
    retry: "重试",
    loading: "加载中",
    none: "无",
    unknown: "未知",
    show_password: "显示密码",
    hide_password: "隐藏密码",
};

pub const CONTROLS_EN: ControlsText = ControlsText {
    online: "Online",
    offline: "Offline",
    last_online: "Last online",
    last_offline: "Last offline",
    on: "On",
    off: "Off",
    enable: "Enable",
    disable: "Disable",
    enabled: "Enabled",
    disabled: "Disabled",
    available: "Available",
    unavailable: "Unavailable",
    reconnecting: "Reconnecting",
    connecting: "Connecting",
    disconnect: "Disconnect",
    disconnected: "Disconnected",
    connected: "Connected",
    status: "Status",
    version: "Version",
    note: "Note",
    detail: "Details",
    name: "Name",
    type_label: "Type",
    value: "Value",
    default_label: "Default",
    confirm: "Confirm",
    cancel: "Cancel",
    ok: "OK",
    save: "Save",
    close: "Close",
    back: "Back",
    more: "More",
    copy: "Copy",
    retry: "Retry",
    loading: "Loading",
    none: "None",
    unknown: "Unknown",
    show_password: "Show password",
    hide_password: "Hide password",
};

pub fn controls_t(lang: Lang) -> &'static ControlsText {
    match lang {
        Lang::Zh => &CONTROLS_ZH,
        Lang::En => &CONTROLS_EN,
    }
}

/// Localized status word for an ASCII status code such as `"online"`,
/// `"offline"`, `"connecting"`, `"reconnecting"`, `"connected"`,
/// `"disconnected"`. Logic (`is_online`, `status_color`) must compare stable
/// status codes rather than localized text; unknown codes return `""`.
pub fn control_status_text(lang: Lang, status_code: &str) -> &'static str {
    let t = controls_t(lang);
    match status_code {
        "online" => t.online,
        "offline" => t.offline,
        "connecting" => t.connecting,
        "reconnecting" => t.reconnecting,
        "connected" => t.connected,
        "disconnected" => t.disconnected,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every field in these structs is `&'static str` (same size and alignment),
    // so size_of::<T>() / size_of::<&str>() is the exact declared field count.
    const fn field_count<T>() -> usize {
        std::mem::size_of::<T>() / std::mem::size_of::<&'static str>()
    }

    fn check_table_pair(name: &str, zh: &[&str], en: &[&str], expected_fields: usize) {
        assert_eq!(zh.len(), en.len(), "{name}: ZH/EN length mismatch");
        assert_eq!(
            zh.len(),
            expected_fields,
            "{name}: field array must list every struct field exactly once"
        );
        for (idx, s) in zh.iter().enumerate() {
            assert!(!s.trim().is_empty(), "{name}: ZH field #{idx} is empty");
        }
        for (idx, s) in en.iter().enumerate() {
            assert!(
                s.is_ascii(),
                "{name}: EN field #{idx} contains non-ASCII: {s:?}"
            );
            assert!(!s.is_empty(), "{name}: EN field #{idx} is empty");
        }
    }

    #[test]
    fn settings_tables_are_aligned_nonempty_and_english_is_ascii() {
        let zh = [
            SETTINGS_ZH.cat_quality,
            SETTINGS_ZH.cat_codec,
            SETTINGS_ZH.cat_sound,
            SETTINGS_ZH.cat_extra,
            SETTINGS_ZH.subpage_codec,
            SETTINGS_ZH.subpage_weak_network,
            SETTINGS_ZH.back,
            SETTINGS_ZH.follow_screen,
            SETTINGS_ZH.auto,
            SETTINGS_ZH.auto_negotiate,
            SETTINGS_ZH.lossless_selected,
            SETTINGS_ZH.quality_tiers,
            SETTINGS_ZH.lossless,
            SETTINGS_ZH.chroma_444_truecolor,
            SETTINGS_ZH.lossless_needs_codec_page,
            SETTINGS_ZH.lossless_codec_hint,
            SETTINGS_ZH.custom_bitrate,
            SETTINGS_ZH.bitrate_limit,
            SETTINGS_ZH.frame_rate,
            SETTINGS_ZH.frame_rate_auto,
            SETTINGS_ZH.limit_label,
            SETTINGS_ZH.current_value,
            SETTINGS_ZH.unit_mbps,
            SETTINGS_ZH.unit_fps,
            SETTINGS_ZH.weak_network_policy,
            SETTINGS_ZH.weak_network_reduce,
            SETTINGS_ZH.share_settings,
            SETTINGS_ZH.copy_link,
            SETTINGS_ZH.minus_sign,
            SETTINGS_ZH.codec_auto,
            SETTINGS_ZH.codec_h264,
            SETTINGS_ZH.codec_h265,
            SETTINGS_ZH.codec_av1,
            SETTINGS_ZH.codec_change_note,
            SETTINGS_ZH.codec_preference_group,
            SETTINGS_ZH.decode_color_group,
            SETTINGS_ZH.allow_10bit,
            SETTINGS_ZH.allow_10bit_hint,
            SETTINGS_ZH.software_444,
            SETTINGS_ZH.software_444_hint,
            SETTINGS_ZH.lossless_quality,
            SETTINGS_ZH.lossless_quality_hint_on,
            SETTINGS_ZH.need_software_444_first,
            SETTINGS_ZH.chroma_444_keep_tier,
            SETTINGS_ZH.chroma_444_included_in_lossless,
            SETTINGS_ZH.chroma_444_only_hint,
            SETTINGS_ZH.request_hdr,
            SETTINGS_ZH.request_hdr_hint,
            SETTINGS_ZH.decoder_declaration_group,
            SETTINGS_ZH.dec_h264_hw,
            SETTINGS_ZH.dec_h264_sw,
            SETTINGS_ZH.dec_h264_444_sw,
            SETTINGS_ZH.dec_hevc_main10,
            SETTINGS_ZH.dec_h265_hw,
            SETTINGS_ZH.dec_h265_sw,
            SETTINGS_ZH.dec_av1_hw,
            SETTINGS_ZH.dec_av1_sw,
            SETTINGS_ZH.no_decoder_available,
            SETTINGS_ZH.decoder_estimate_note,
            SETTINGS_ZH.host_volume,
            SETTINGS_ZH.mute_host,
            SETTINGS_ZH.mute_host_hint,
            SETTINGS_ZH.mic_panel_note,
            SETTINGS_ZH.clipboard_group,
            SETTINGS_ZH.clipboard_sync,
            SETTINGS_ZH.clipboard_sync_hint,
            SETTINGS_ZH.clipboard_files,
            SETTINGS_ZH.clipboard_files_hint,
            SETTINGS_ZH.pull_clipboard_now,
            SETTINGS_ZH.pull_clipboard_need_session,
            SETTINGS_ZH.picture_tools_group,
            SETTINGS_ZH.sharpen,
            SETTINGS_ZH.sharpen_hint,
            SETTINGS_ZH.color_filter,
            SETTINGS_ZH.filter_standard,
            SETTINGS_ZH.filter_standard_hint,
            SETTINGS_ZH.filter_vivid,
            SETTINGS_ZH.filter_vivid_hint,
            SETTINGS_ZH.filter_night,
            SETTINGS_ZH.filter_night_hint,
            SETTINGS_ZH.filter_mono,
            SETTINGS_ZH.filter_mono_hint,
            SETTINGS_ZH.filter_warm,
            SETTINGS_ZH.filter_warm_hint,
            SETTINGS_ZH.show_crosshair,
            SETTINGS_ZH.show_crosshair_hint,
            SETTINGS_ZH.show_grid,
            SETTINGS_ZH.show_grid_hint,
            SETTINGS_ZH.storage_permissions_group,
            SETTINGS_ZH.all_files_access,
            SETTINGS_ZH.permission_granted,
            SETTINGS_ZH.permission_not_granted,
            SETTINGS_ZH.browse_all_storage,
            SETTINGS_ZH.browse_all_storage_hint,
            SETTINGS_ZH.open_system_permissions,
            SETTINGS_ZH.appearance_theme,
            SETTINGS_ZH.theme_system,
            SETTINGS_ZH.theme_dark,
            SETTINGS_ZH.theme_light,
            SETTINGS_ZH.theme_hint,
            SETTINGS_ZH.ui_language,
            SETTINGS_ZH.lang_zh_cn,
            SETTINGS_ZH.lang_en,
            SETTINGS_ZH.touchpad_sensitivity,
            SETTINGS_ZH.touchpad_sensitivity_hint,
            SETTINGS_ZH.natural_scroll,
            SETTINGS_ZH.scroll_direction_note,
            SETTINGS_ZH.background_remote_audio,
            SETTINGS_ZH.background_audio_note,
            SETTINGS_ZH.touch_explore_direct_touch,
            SETTINGS_ZH.touch_explore_isolation_note,
            SETTINGS_ZH.open_source_font_license,
            SETTINGS_ZH.open_source_font_license_hint,
            SETTINGS_ZH.brand_slogan,
            SETTINGS_ZH.curve_linear,
            SETTINGS_ZH.curve_high,
            SETTINGS_ZH.prefer_reduce_fps,
            SETTINGS_ZH.prefer_reduce_bitrate,
            SETTINGS_ZH.natural_scroll_short,
            SETTINGS_ZH.sens_preset_low,
            SETTINGS_ZH.sens_preset_std,
            SETTINGS_ZH.sens_preset_high,
            SETTINGS_ZH.dl_continue_min_note,
            SETTINGS_ZH.mic_host_receiving_suffix,
            SETTINGS_ZH.mic_cancel_start_wait,
            SETTINGS_ZH.mic_retry_enable,
            SETTINGS_ZH.retry_request_again,
            SETTINGS_ZH.open_clipboard_card,
            SETTINGS_ZH.retry_refresh_action,
            SETTINGS_ZH.retry_save_action,
            SETTINGS_ZH.relogin_action,
            SETTINGS_ZH.request_notification_perm,
            SETTINGS_ZH.view_transfer_action,
            SETTINGS_ZH.bg_transfer_continues,
            SETTINGS_ZH.disconnect_session,
            SETTINGS_ZH.direct_mode_label,
            SETTINGS_ZH.segment_password_mode_label,
            SETTINGS_ZH.segment_mode_label,
            SETTINGS_ZH.clipboard_perm_available,
            SETTINGS_ZH.no_clipboard_perm_ascii,
            SETTINGS_ZH.password_mode_short,
            SETTINGS_ZH.paste_overwrites_clipboard,
            SETTINGS_ZH.this_device_fallback,
            SETTINGS_ZH.codec_host_picks,
            SETTINGS_ZH.codec_h264_note,
            SETTINGS_ZH.codec_h265_note,
            SETTINGS_ZH.codec_av1_note,
            SETTINGS_ZH.codec_auto_note_long,
            SETTINGS_ZH.weak_fps_first,
            SETTINGS_ZH.weak_quality_first,
            SETTINGS_ZH.weak_strategy_note_long,
            SETTINGS_ZH.av_sync_label,
            SETTINGS_ZH.cinema_mode_label,
            SETTINGS_ZH.cinema_mode_note,
            SETTINGS_ZH.background_audio_label,
            SETTINGS_ZH.background_audio_keep,
            SETTINGS_ZH.background_audio_note_long,
            SETTINGS_ZH.link_copied_fallback_note,
            SETTINGS_ZH.audio_and_mic_title,
            SETTINGS_ZH.screens_and_camera_title,
            SETTINGS_ZH.no_active_session,
            SETTINGS_ZH.display_and_topology_title,
            SETTINGS_ZH.files_need_session_note,
            SETTINGS_ZH.trackpad_note_long,
            SETTINGS_ZH.accel_curve_label,
            SETTINGS_ZH.accel_linear_note,
            SETTINGS_ZH.accel_std_note,
            SETTINGS_ZH.accel_fast_note,
            SETTINGS_ZH.natural_scroll_mac_note,
            SETTINGS_ZH.trackpad_gesture_tips,
            SETTINGS_ZH.trackpad_tip_a11y,
            SETTINGS_ZH.local_keyboard_group,
            SETTINGS_ZH.secure_kb_compat_label,
            SETTINGS_ZH.secure_kb_compat_note,
            SETTINGS_ZH.connect_no_reply_end,
            SETTINGS_ZH.switch_applies_control,
            SETTINGS_ZH.viewer_ended_label,
            SETTINGS_ZH.clipboard_unwritable_long_copy,
            SETTINGS_ZH.retry_copy_label,
        ];
        let en = [
            SETTINGS_EN.cat_quality,
            SETTINGS_EN.cat_codec,
            SETTINGS_EN.cat_sound,
            SETTINGS_EN.cat_extra,
            SETTINGS_EN.subpage_codec,
            SETTINGS_EN.subpage_weak_network,
            SETTINGS_EN.back,
            SETTINGS_EN.follow_screen,
            SETTINGS_EN.auto,
            SETTINGS_EN.auto_negotiate,
            SETTINGS_EN.lossless_selected,
            SETTINGS_EN.quality_tiers,
            SETTINGS_EN.lossless,
            SETTINGS_EN.chroma_444_truecolor,
            SETTINGS_EN.lossless_needs_codec_page,
            SETTINGS_EN.lossless_codec_hint,
            SETTINGS_EN.custom_bitrate,
            SETTINGS_EN.bitrate_limit,
            SETTINGS_EN.frame_rate,
            SETTINGS_EN.frame_rate_auto,
            SETTINGS_EN.limit_label,
            SETTINGS_EN.current_value,
            SETTINGS_EN.unit_mbps,
            SETTINGS_EN.unit_fps,
            SETTINGS_EN.weak_network_policy,
            SETTINGS_EN.weak_network_reduce,
            SETTINGS_EN.share_settings,
            SETTINGS_EN.copy_link,
            SETTINGS_EN.minus_sign,
            SETTINGS_EN.codec_auto,
            SETTINGS_EN.codec_h264,
            SETTINGS_EN.codec_h265,
            SETTINGS_EN.codec_av1,
            SETTINGS_EN.codec_change_note,
            SETTINGS_EN.codec_preference_group,
            SETTINGS_EN.decode_color_group,
            SETTINGS_EN.allow_10bit,
            SETTINGS_EN.allow_10bit_hint,
            SETTINGS_EN.software_444,
            SETTINGS_EN.software_444_hint,
            SETTINGS_EN.lossless_quality,
            SETTINGS_EN.lossless_quality_hint_on,
            SETTINGS_EN.need_software_444_first,
            SETTINGS_EN.chroma_444_keep_tier,
            SETTINGS_EN.chroma_444_included_in_lossless,
            SETTINGS_EN.chroma_444_only_hint,
            SETTINGS_EN.request_hdr,
            SETTINGS_EN.request_hdr_hint,
            SETTINGS_EN.decoder_declaration_group,
            SETTINGS_EN.dec_h264_hw,
            SETTINGS_EN.dec_h264_sw,
            SETTINGS_EN.dec_h264_444_sw,
            SETTINGS_EN.dec_hevc_main10,
            SETTINGS_EN.dec_h265_hw,
            SETTINGS_EN.dec_h265_sw,
            SETTINGS_EN.dec_av1_hw,
            SETTINGS_EN.dec_av1_sw,
            SETTINGS_EN.no_decoder_available,
            SETTINGS_EN.decoder_estimate_note,
            SETTINGS_EN.host_volume,
            SETTINGS_EN.mute_host,
            SETTINGS_EN.mute_host_hint,
            SETTINGS_EN.mic_panel_note,
            SETTINGS_EN.clipboard_group,
            SETTINGS_EN.clipboard_sync,
            SETTINGS_EN.clipboard_sync_hint,
            SETTINGS_EN.clipboard_files,
            SETTINGS_EN.clipboard_files_hint,
            SETTINGS_EN.pull_clipboard_now,
            SETTINGS_EN.pull_clipboard_need_session,
            SETTINGS_EN.picture_tools_group,
            SETTINGS_EN.sharpen,
            SETTINGS_EN.sharpen_hint,
            SETTINGS_EN.color_filter,
            SETTINGS_EN.filter_standard,
            SETTINGS_EN.filter_standard_hint,
            SETTINGS_EN.filter_vivid,
            SETTINGS_EN.filter_vivid_hint,
            SETTINGS_EN.filter_night,
            SETTINGS_EN.filter_night_hint,
            SETTINGS_EN.filter_mono,
            SETTINGS_EN.filter_mono_hint,
            SETTINGS_EN.filter_warm,
            SETTINGS_EN.filter_warm_hint,
            SETTINGS_EN.show_crosshair,
            SETTINGS_EN.show_crosshair_hint,
            SETTINGS_EN.show_grid,
            SETTINGS_EN.show_grid_hint,
            SETTINGS_EN.storage_permissions_group,
            SETTINGS_EN.all_files_access,
            SETTINGS_EN.permission_granted,
            SETTINGS_EN.permission_not_granted,
            SETTINGS_EN.browse_all_storage,
            SETTINGS_EN.browse_all_storage_hint,
            SETTINGS_EN.open_system_permissions,
            SETTINGS_EN.appearance_theme,
            SETTINGS_EN.theme_system,
            SETTINGS_EN.theme_dark,
            SETTINGS_EN.theme_light,
            SETTINGS_EN.theme_hint,
            SETTINGS_EN.ui_language,
            SETTINGS_EN.lang_zh_cn,
            SETTINGS_EN.lang_en,
            SETTINGS_EN.touchpad_sensitivity,
            SETTINGS_EN.touchpad_sensitivity_hint,
            SETTINGS_EN.natural_scroll,
            SETTINGS_EN.scroll_direction_note,
            SETTINGS_EN.background_remote_audio,
            SETTINGS_EN.background_audio_note,
            SETTINGS_EN.touch_explore_direct_touch,
            SETTINGS_EN.touch_explore_isolation_note,
            SETTINGS_EN.open_source_font_license,
            SETTINGS_EN.open_source_font_license_hint,
            SETTINGS_EN.brand_slogan,
            SETTINGS_EN.curve_linear,
            SETTINGS_EN.curve_high,
            SETTINGS_EN.prefer_reduce_fps,
            SETTINGS_EN.prefer_reduce_bitrate,
            SETTINGS_EN.natural_scroll_short,
            SETTINGS_EN.sens_preset_low,
            SETTINGS_EN.sens_preset_std,
            SETTINGS_EN.sens_preset_high,
            SETTINGS_EN.dl_continue_min_note,
            SETTINGS_EN.mic_host_receiving_suffix,
            SETTINGS_EN.mic_cancel_start_wait,
            SETTINGS_EN.mic_retry_enable,
            SETTINGS_EN.retry_request_again,
            SETTINGS_EN.open_clipboard_card,
            SETTINGS_EN.retry_refresh_action,
            SETTINGS_EN.retry_save_action,
            SETTINGS_EN.relogin_action,
            SETTINGS_EN.request_notification_perm,
            SETTINGS_EN.view_transfer_action,
            SETTINGS_EN.bg_transfer_continues,
            SETTINGS_EN.disconnect_session,
            SETTINGS_EN.direct_mode_label,
            SETTINGS_EN.segment_password_mode_label,
            SETTINGS_EN.segment_mode_label,
            SETTINGS_EN.clipboard_perm_available,
            SETTINGS_EN.no_clipboard_perm_ascii,
            SETTINGS_EN.password_mode_short,
            SETTINGS_EN.paste_overwrites_clipboard,
            SETTINGS_EN.this_device_fallback,
            SETTINGS_EN.codec_host_picks,
            SETTINGS_EN.codec_h264_note,
            SETTINGS_EN.codec_h265_note,
            SETTINGS_EN.codec_av1_note,
            SETTINGS_EN.codec_auto_note_long,
            SETTINGS_EN.weak_fps_first,
            SETTINGS_EN.weak_quality_first,
            SETTINGS_EN.weak_strategy_note_long,
            SETTINGS_EN.av_sync_label,
            SETTINGS_EN.cinema_mode_label,
            SETTINGS_EN.cinema_mode_note,
            SETTINGS_EN.background_audio_label,
            SETTINGS_EN.background_audio_keep,
            SETTINGS_EN.background_audio_note_long,
            SETTINGS_EN.link_copied_fallback_note,
            SETTINGS_EN.audio_and_mic_title,
            SETTINGS_EN.screens_and_camera_title,
            SETTINGS_EN.no_active_session,
            SETTINGS_EN.display_and_topology_title,
            SETTINGS_EN.files_need_session_note,
            SETTINGS_EN.trackpad_note_long,
            SETTINGS_EN.accel_curve_label,
            SETTINGS_EN.accel_linear_note,
            SETTINGS_EN.accel_std_note,
            SETTINGS_EN.accel_fast_note,
            SETTINGS_EN.natural_scroll_mac_note,
            SETTINGS_EN.trackpad_gesture_tips,
            SETTINGS_EN.trackpad_tip_a11y,
            SETTINGS_EN.local_keyboard_group,
            SETTINGS_EN.secure_kb_compat_label,
            SETTINGS_EN.secure_kb_compat_note,
            SETTINGS_EN.connect_no_reply_end,
            SETTINGS_EN.switch_applies_control,
            SETTINGS_EN.viewer_ended_label,
            SETTINGS_EN.clipboard_unwritable_long_copy,
            SETTINGS_EN.retry_copy_label,
        ];
        check_table_pair("SettingsText", &zh, &en, field_count::<SettingsText>());
    }

    #[test]
    fn display_tables_are_aligned_nonempty_and_english_is_ascii() {
        let zh = [
            DISPLAY_ZH.kind_physical,
            DISPLAY_ZH.kind_virtual,
            DISPLAY_ZH.kind_exclusive,
            DISPLAY_ZH.kind_fallback,
            DISPLAY_ZH.kind_foreign,
            DISPLAY_ZH.kind_camera,
            DISPLAY_ZH.primary_chip,
            DISPLAY_ZH.current_chip,
            DISPLAY_ZH.switching,
            DISPLAY_ZH.switching_ellipsis,
            DISPLAY_ZH.cancel,
            DISPLAY_ZH.close_notice,
            DISPLAY_ZH.screens_section,
            DISPLAY_ZH.no_screens_reported,
            DISPLAY_ZH.pip_short,
            DISPLAY_ZH.pip_close_short,
            DISPLAY_ZH.watch,
            DISPLAY_ZH.watch_camera,
            DISPLAY_ZH.open_pip,
            DISPLAY_ZH.close_pip,
            DISPLAY_ZH.set_pip,
            DISPLAY_ZH.stop_pip,
            DISPLAY_ZH.picture_in_picture,
            DISPLAY_ZH.no_cameras_reported,
            DISPLAY_ZH.topology_switching_default,
            DISPLAY_ZH.virtual_screens_section,
            DISPLAY_ZH.new_virtual_screen,
            DISPLAY_ZH.width_minus,
            DISPLAY_ZH.width_plus,
            DISPLAY_ZH.height_minus,
            DISPLAY_ZH.height_plus,
            DISPLAY_ZH.create_virtual_screen,
            DISPLAY_ZH.no_removable_virtual_screens,
            DISPLAY_ZH.remove_virtual_screen_title,
            DISPLAY_ZH.super_screen_section,
            DISPLAY_ZH.super_screen_note,
            DISPLAY_ZH.exit_super_screen,
            DISPLAY_ZH.super_screen_unsupported_state,
            DISPLAY_ZH.super_screen_dpi,
            DISPLAY_ZH.scale_minus,
            DISPLAY_ZH.scale_plus,
            DISPLAY_ZH.virtual_unavailable_generic,
            DISPLAY_ZH.display_settings_section,
            DISPLAY_ZH.no_configurable_displays,
            DISPLAY_ZH.current_screen_section,
            DISPLAY_ZH.display_capability_unavailable_banner,
            DISPLAY_ZH.hdr_on,
            DISPLAY_ZH.hdr_supported,
            DISPLAY_ZH.resolution_section,
            DISPLAY_ZH.keep_current,
            DISPLAY_ZH.selected_label,
            DISPLAY_ZH.gray_resolution_needs_super,
            DISPLAY_ZH.apply_resolution,
            DISPLAY_ZH.apply_resolution_super,
            DISPLAY_ZH.original_resolution,
            DISPLAY_ZH.dpi_section,
            DISPLAY_ZH.dpi_not_reported,
            DISPLAY_ZH.dpi_capability_unavailable,
            DISPLAY_ZH.dpi_not_in_supported_list,
            DISPLAY_ZH.apply_dpi,
            DISPLAY_ZH.apply_status_section,
            DISPLAY_ZH.waiting_host_confirm,
            DISPLAY_ZH.stop_waiting,
            DISPLAY_ZH.camera_controls_section,
            DISPLAY_ZH.camera_video_source_only,
            DISPLAY_ZH.open_video,
            DISPLAY_ZH.open_camera,
            DISPLAY_ZH.close_video,
            DISPLAY_ZH.close_camera,
            DISPLAY_ZH.picture_and_params_section,
            DISPLAY_ZH.params_saved_local,
            DISPLAY_ZH.params_session_custom,
            DISPLAY_ZH.params_owner_default,
            DISPLAY_ZH.restore_default,
            DISPLAY_ZH.no_camera_adjustments,
            DISPLAY_ZH.camera_automatic,
            DISPLAY_ZH.camera_mirror,
            DISPLAY_ZH.camera_rotation,
            DISPLAY_ZH.camera_mode,
            DISPLAY_ZH.camera_adjustments,
            DISPLAY_ZH.camera_color,
            DISPLAY_ZH.brightness,
            DISPLAY_ZH.contrast,
            DISPLAY_ZH.hue,
            DISPLAY_ZH.saturation,
            DISPLAY_ZH.sharpness,
            DISPLAY_ZH.gamma,
            DISPLAY_ZH.white_balance,
            DISPLAY_ZH.backlight,
            DISPLAY_ZH.gain,
            DISPLAY_ZH.anti_flicker,
            DISPLAY_ZH.exposure,
            DISPLAY_ZH.focus,
            DISPLAY_ZH.zoom,
            DISPLAY_ZH.reason_generic_unavailable,
            DISPLAY_ZH.reason_watch_only,
            DISPLAY_ZH.reason_need_session,
            DISPLAY_ZH.reason_no_virtual_support,
            DISPLAY_ZH.reason_in_super_screen,
            DISPLAY_ZH.reason_display_limit,
            DISPLAY_ZH.reason_virtual_limit,
            DISPLAY_ZH.reason_no_video_track,
            DISPLAY_ZH.reason_not_ready,
            DISPLAY_ZH.reason_busy,
            DISPLAY_ZH.cam_err_in_use,
            DISPLAY_ZH.cam_err_privacy_denied,
            DISPLAY_ZH.cam_err_not_found,
            DISPLAY_ZH.cam_err_removed,
            DISPLAY_ZH.cam_err_no_mode,
            DISPLAY_ZH.cam_err_open_failed,
            DISPLAY_ZH.cam_err_read_failed,
            DISPLAY_ZH.cam_err_not_allowed,
            DISPLAY_ZH.hdr_enabled_suffix,
            DISPLAY_ZH.hdr_supported_suffix,
        ];
        let en = [
            DISPLAY_EN.kind_physical,
            DISPLAY_EN.kind_virtual,
            DISPLAY_EN.kind_exclusive,
            DISPLAY_EN.kind_fallback,
            DISPLAY_EN.kind_foreign,
            DISPLAY_EN.kind_camera,
            DISPLAY_EN.primary_chip,
            DISPLAY_EN.current_chip,
            DISPLAY_EN.switching,
            DISPLAY_EN.switching_ellipsis,
            DISPLAY_EN.cancel,
            DISPLAY_EN.close_notice,
            DISPLAY_EN.screens_section,
            DISPLAY_EN.no_screens_reported,
            DISPLAY_EN.pip_short,
            DISPLAY_EN.pip_close_short,
            DISPLAY_EN.watch,
            DISPLAY_EN.watch_camera,
            DISPLAY_EN.open_pip,
            DISPLAY_EN.close_pip,
            DISPLAY_EN.set_pip,
            DISPLAY_EN.stop_pip,
            DISPLAY_EN.picture_in_picture,
            DISPLAY_EN.no_cameras_reported,
            DISPLAY_EN.topology_switching_default,
            DISPLAY_EN.virtual_screens_section,
            DISPLAY_EN.new_virtual_screen,
            DISPLAY_EN.width_minus,
            DISPLAY_EN.width_plus,
            DISPLAY_EN.height_minus,
            DISPLAY_EN.height_plus,
            DISPLAY_EN.create_virtual_screen,
            DISPLAY_EN.no_removable_virtual_screens,
            DISPLAY_EN.remove_virtual_screen_title,
            DISPLAY_EN.super_screen_section,
            DISPLAY_EN.super_screen_note,
            DISPLAY_EN.exit_super_screen,
            DISPLAY_EN.super_screen_unsupported_state,
            DISPLAY_EN.super_screen_dpi,
            DISPLAY_EN.scale_minus,
            DISPLAY_EN.scale_plus,
            DISPLAY_EN.virtual_unavailable_generic,
            DISPLAY_EN.display_settings_section,
            DISPLAY_EN.no_configurable_displays,
            DISPLAY_EN.current_screen_section,
            DISPLAY_EN.display_capability_unavailable_banner,
            DISPLAY_EN.hdr_on,
            DISPLAY_EN.hdr_supported,
            DISPLAY_EN.resolution_section,
            DISPLAY_EN.keep_current,
            DISPLAY_EN.selected_label,
            DISPLAY_EN.gray_resolution_needs_super,
            DISPLAY_EN.apply_resolution,
            DISPLAY_EN.apply_resolution_super,
            DISPLAY_EN.original_resolution,
            DISPLAY_EN.dpi_section,
            DISPLAY_EN.dpi_not_reported,
            DISPLAY_EN.dpi_capability_unavailable,
            DISPLAY_EN.dpi_not_in_supported_list,
            DISPLAY_EN.apply_dpi,
            DISPLAY_EN.apply_status_section,
            DISPLAY_EN.waiting_host_confirm,
            DISPLAY_EN.stop_waiting,
            DISPLAY_EN.camera_controls_section,
            DISPLAY_EN.camera_video_source_only,
            DISPLAY_EN.open_video,
            DISPLAY_EN.open_camera,
            DISPLAY_EN.close_video,
            DISPLAY_EN.close_camera,
            DISPLAY_EN.picture_and_params_section,
            DISPLAY_EN.params_saved_local,
            DISPLAY_EN.params_session_custom,
            DISPLAY_EN.params_owner_default,
            DISPLAY_EN.restore_default,
            DISPLAY_EN.no_camera_adjustments,
            DISPLAY_EN.camera_automatic,
            DISPLAY_EN.camera_mirror,
            DISPLAY_EN.camera_rotation,
            DISPLAY_EN.camera_mode,
            DISPLAY_EN.camera_adjustments,
            DISPLAY_EN.camera_color,
            DISPLAY_EN.brightness,
            DISPLAY_EN.contrast,
            DISPLAY_EN.hue,
            DISPLAY_EN.saturation,
            DISPLAY_EN.sharpness,
            DISPLAY_EN.gamma,
            DISPLAY_EN.white_balance,
            DISPLAY_EN.backlight,
            DISPLAY_EN.gain,
            DISPLAY_EN.anti_flicker,
            DISPLAY_EN.exposure,
            DISPLAY_EN.focus,
            DISPLAY_EN.zoom,
            DISPLAY_EN.reason_generic_unavailable,
            DISPLAY_EN.reason_watch_only,
            DISPLAY_EN.reason_need_session,
            DISPLAY_EN.reason_no_virtual_support,
            DISPLAY_EN.reason_in_super_screen,
            DISPLAY_EN.reason_display_limit,
            DISPLAY_EN.reason_virtual_limit,
            DISPLAY_EN.reason_no_video_track,
            DISPLAY_EN.reason_not_ready,
            DISPLAY_EN.reason_busy,
            DISPLAY_EN.cam_err_in_use,
            DISPLAY_EN.cam_err_privacy_denied,
            DISPLAY_EN.cam_err_not_found,
            DISPLAY_EN.cam_err_removed,
            DISPLAY_EN.cam_err_no_mode,
            DISPLAY_EN.cam_err_open_failed,
            DISPLAY_EN.cam_err_read_failed,
            DISPLAY_EN.cam_err_not_allowed,
            DISPLAY_EN.hdr_enabled_suffix,
            DISPLAY_EN.hdr_supported_suffix,
        ];
        check_table_pair("DisplayText", &zh, &en, field_count::<DisplayText>());
    }

    #[test]
    fn controls_tables_are_aligned_nonempty_and_english_is_ascii() {
        let zh = [
            CONTROLS_ZH.online,
            CONTROLS_ZH.offline,
            CONTROLS_ZH.last_online,
            CONTROLS_ZH.last_offline,
            CONTROLS_ZH.on,
            CONTROLS_ZH.off,
            CONTROLS_ZH.enable,
            CONTROLS_ZH.disable,
            CONTROLS_ZH.enabled,
            CONTROLS_ZH.disabled,
            CONTROLS_ZH.available,
            CONTROLS_ZH.unavailable,
            CONTROLS_ZH.reconnecting,
            CONTROLS_ZH.connecting,
            CONTROLS_ZH.disconnect,
            CONTROLS_ZH.disconnected,
            CONTROLS_ZH.connected,
            CONTROLS_ZH.status,
            CONTROLS_ZH.version,
            CONTROLS_ZH.note,
            CONTROLS_ZH.detail,
            CONTROLS_ZH.name,
            CONTROLS_ZH.type_label,
            CONTROLS_ZH.value,
            CONTROLS_ZH.default_label,
            CONTROLS_ZH.confirm,
            CONTROLS_ZH.cancel,
            CONTROLS_ZH.ok,
            CONTROLS_ZH.save,
            CONTROLS_ZH.close,
            CONTROLS_ZH.back,
            CONTROLS_ZH.more,
            CONTROLS_ZH.copy,
            CONTROLS_ZH.retry,
            CONTROLS_ZH.loading,
            CONTROLS_ZH.none,
            CONTROLS_ZH.unknown,
            CONTROLS_ZH.show_password,
            CONTROLS_ZH.hide_password,
        ];
        let en = [
            CONTROLS_EN.online,
            CONTROLS_EN.offline,
            CONTROLS_EN.last_online,
            CONTROLS_EN.last_offline,
            CONTROLS_EN.on,
            CONTROLS_EN.off,
            CONTROLS_EN.enable,
            CONTROLS_EN.disable,
            CONTROLS_EN.enabled,
            CONTROLS_EN.disabled,
            CONTROLS_EN.available,
            CONTROLS_EN.unavailable,
            CONTROLS_EN.reconnecting,
            CONTROLS_EN.connecting,
            CONTROLS_EN.disconnect,
            CONTROLS_EN.disconnected,
            CONTROLS_EN.connected,
            CONTROLS_EN.status,
            CONTROLS_EN.version,
            CONTROLS_EN.note,
            CONTROLS_EN.detail,
            CONTROLS_EN.name,
            CONTROLS_EN.type_label,
            CONTROLS_EN.value,
            CONTROLS_EN.default_label,
            CONTROLS_EN.confirm,
            CONTROLS_EN.cancel,
            CONTROLS_EN.ok,
            CONTROLS_EN.save,
            CONTROLS_EN.close,
            CONTROLS_EN.back,
            CONTROLS_EN.more,
            CONTROLS_EN.copy,
            CONTROLS_EN.retry,
            CONTROLS_EN.loading,
            CONTROLS_EN.none,
            CONTROLS_EN.unknown,
            CONTROLS_EN.show_password,
            CONTROLS_EN.hide_password,
        ];
        check_table_pair("ControlsText", &zh, &en, field_count::<ControlsText>());
    }

    fn check_fmt2(name: &str, zh: String, en: String, p1: &str, p2: &str) {
        assert!(en.is_ascii(), "{name}: EN output not ASCII: {en:?}");
        assert!(!zh.is_empty(), "{name}: ZH output empty");
        for p in [p1, p2] {
            assert!(en.contains(p), "{name}: EN missing {p:?}: {en:?}");
            assert!(zh.contains(p), "{name}: ZH missing {p:?}: {zh:?}");
        }
    }

    #[test]
    fn settings_fmt_functions_are_bilingual_ascii_safe_and_keep_params() {
        let s1 = "35".to_string();
        check_fmt2(
            "fmt_bitrate_limit_title",
            fmt_bitrate_limit_title(Lang::Zh, 35),
            fmt_bitrate_limit_title(Lang::En, 35),
            &s1,
            "Mbps",
        );
        check_fmt2(
            "fmt_bitrate_max_note",
            fmt_bitrate_max_note(Lang::Zh, 200),
            fmt_bitrate_max_note(Lang::En, 200),
            "200",
            "Mbps",
        );
        check_fmt2(
            "fmt_bitrate_mbps",
            fmt_bitrate_mbps(Lang::Zh, 20),
            fmt_bitrate_mbps(Lang::En, 20),
            "20",
            "Mbps",
        );
        check_fmt2(
            "fmt_host_encoding_tier",
            fmt_host_encoding_tier(Lang::Zh, "High"),
            fmt_host_encoding_tier(Lang::En, "High"),
            "High",
            "High",
        );
        check_fmt2(
            "fmt_host_sending_fps",
            fmt_host_sending_fps(Lang::Zh, 60),
            fmt_host_sending_fps(Lang::En, 60),
            "60",
            "FPS",
        );
        check_fmt2(
            "fmt_frame_rate_fps",
            fmt_frame_rate_fps(Lang::Zh, 75),
            fmt_frame_rate_fps(Lang::En, 75),
            "75",
            "FPS",
        );
        check_fmt2(
            "fmt_rate_value",
            fmt_rate_value(Lang::Zh, 90, "FPS"),
            fmt_rate_value(Lang::En, 90, "FPS"),
            "90",
            "FPS",
        );

        for (code, want_zh) in [
            ("auto", SETTINGS_ZH.codec_auto),
            ("h264", SETTINGS_ZH.codec_h264),
            ("hevc", SETTINGS_ZH.codec_h265),
            ("h265", SETTINGS_ZH.codec_h265),
            ("av1", SETTINGS_ZH.codec_av1),
        ] {
            assert_eq!(codec_choice_label(Lang::Zh, code), want_zh);
            assert!(codec_choice_label(Lang::En, code).is_ascii());
        }
        for code in 0u8..=4 {
            let (zl, zh_hint) = color_filter_text(Lang::Zh, code);
            let (el, en_hint) = color_filter_text(Lang::En, code);
            assert!(!zl.is_empty() && !zh_hint.is_empty());
            assert!(el.is_ascii() && en_hint.is_ascii());
        }
        for code in [
            "h264_hw",
            "h264_sw",
            "h264_444_sw",
            "hevc_main10",
            "h265_hw",
            "h265_sw",
            "av1_hw",
            "av1_sw",
        ] {
            let z = decoder_kind_label(Lang::Zh, code).expect("known decoder code");
            let e = decoder_kind_label(Lang::En, code).expect("known decoder code");
            assert!(!z.is_empty() && e.is_ascii(), "decoder code {code}");
        }
        assert_eq!(decoder_kind_label(Lang::En, "unknown"), None);
    }

    #[test]
    fn display_fmt_functions_are_bilingual_ascii_safe_and_keep_params() {
        check_fmt2(
            "fmt_default_camera_name",
            fmt_default_camera_name(Lang::Zh, 20),
            fmt_default_camera_name(Lang::En, 20),
            "20",
            "20",
        );
        check_fmt2(
            "fmt_screen_default_name",
            fmt_screen_default_name(Lang::Zh, "Virtual", 11),
            fmt_screen_default_name(Lang::En, "Virtual", 11),
            "Virtual",
            "11",
        );
        check_fmt2(
            "fmt_primary_short_label",
            fmt_primary_short_label(Lang::Zh, "Main"),
            fmt_primary_short_label(Lang::En, "Main"),
            "Main",
            "Main",
        );
        check_fmt2(
            "fmt_resolution_wh",
            fmt_resolution_wh(Lang::Zh, 1920, 1081),
            fmt_resolution_wh(Lang::En, 1920, 1081),
            "1920",
            "1081",
        );
        check_fmt2(
            "fmt_custom_size_note",
            fmt_custom_size_note(Lang::Zh, 2560, 1441),
            fmt_custom_size_note(Lang::En, 2560, 1441),
            "2560",
            "1441",
        );
        check_fmt2(
            "fmt_confirm_remove",
            fmt_confirm_remove(Lang::Zh, "Screen 11"),
            fmt_confirm_remove(Lang::En, "Screen 11"),
            "Screen 11",
            "Screen 11",
        );
        check_fmt2(
            "fmt_remove_named",
            fmt_remove_named(Lang::Zh, "Screen 12"),
            fmt_remove_named(Lang::En, "Screen 12"),
            "Screen 12",
            "Screen 12",
        );
        check_fmt2(
            "fmt_enter_super_screen",
            fmt_enter_super_screen(Lang::Zh, 3840, 2161),
            fmt_enter_super_screen(Lang::En, 3840, 2161),
            "3840",
            "2161",
        );
        check_fmt2(
            "fmt_super_screen_dpi_value",
            fmt_super_screen_dpi_value(Lang::Zh, 125),
            fmt_super_screen_dpi_value(Lang::En, 125),
            "125",
            "%",
        );
        check_fmt2(
            "fmt_screen_detail_refresh",
            fmt_screen_detail_refresh(Lang::Zh, "Physical", 60, 100),
            fmt_screen_detail_refresh(Lang::En, "Physical", 60, 100),
            "Physical",
            "60",
        );
        assert!(fmt_screen_detail_refresh(Lang::En, "Physical", 60, 100).contains("100"));
        assert!(fmt_screen_detail_refresh(Lang::Zh, "Physical", 60, 100).contains("100"));
        check_fmt2(
            "fmt_screen_detail_no_refresh",
            fmt_screen_detail_no_refresh(Lang::Zh, "Virtual", 125),
            fmt_screen_detail_no_refresh(Lang::En, "Virtual", 125),
            "Virtual",
            "125",
        );
        check_fmt2(
            "fmt_camera_resolution_detail",
            fmt_camera_resolution_detail(Lang::Zh, 1280, 720, 23),
            fmt_camera_resolution_detail(Lang::En, 1280, 720, 23),
            "1280",
            "720",
        );
        assert!(fmt_camera_resolution_detail(Lang::En, 1280, 720, 23).contains("23"));
        assert!(fmt_camera_resolution_detail(Lang::Zh, 1280, 720, 23).contains("23"));
        check_fmt2(
            "fmt_camera_mode_label",
            fmt_camera_mode_label(Lang::Zh, 1920, 1080, 30),
            fmt_camera_mode_label(Lang::En, 1920, 1080, 30),
            "1920",
            "30",
        );
        check_fmt2(
            "fmt_camera_chosen_by",
            fmt_camera_chosen_by(Lang::Zh, "Alice"),
            fmt_camera_chosen_by(Lang::En, "Alice"),
            "Alice",
            "Alice",
        );
        check_fmt2(
            "fmt_camera_current_mode",
            fmt_camera_current_mode(Lang::Zh, "1920x1080"),
            fmt_camera_current_mode(Lang::En, "1920x1080"),
            "1920x1080",
            "1920x1080",
        );
        check_fmt2(
            "fmt_camera_auto_value",
            fmt_camera_auto_value(Lang::Zh, 42),
            fmt_camera_auto_value(Lang::En, 42),
            "42",
            "42",
        );
        check_fmt2(
            "fmt_rotation_degrees",
            fmt_rotation_degrees(Lang::Zh, 90),
            fmt_rotation_degrees(Lang::En, 90),
            "90",
            "90",
        );
        assert_eq!(fmt_rotation_degrees(Lang::En, 90), "90 deg");
        assert_eq!(fmt_rotation_degrees(Lang::Zh, 90), "90°");
        check_fmt2(
            "fmt_screen_info_line",
            fmt_screen_info_line(Lang::Zh, "Physical", 2560, 1441, 150),
            fmt_screen_info_line(Lang::En, "Physical", 2560, 1441, 150),
            "2560",
            "1441",
        );
        assert!(fmt_screen_info_line(Lang::En, "Physical", 2560, 1441, 150).contains("150"));
        assert!(fmt_screen_info_line(Lang::Zh, "Physical", 2560, 1441, 150).contains("150"));
        check_fmt2(
            "fmt_recommended_dpi",
            fmt_recommended_dpi(Lang::Zh, 125),
            fmt_recommended_dpi(Lang::En, 125),
            "125",
            "%",
        );
    }

    #[test]
    fn enum_and_reason_mappings_use_ascii_codes_not_chinese_text() {
        for kind in [
            "physical",
            "virtual",
            "exclusive",
            "fallback",
            "foreign",
            "camera",
        ] {
            assert!(!display_kind_label(Lang::Zh, kind).is_empty());
            assert!(display_kind_label(Lang::En, kind).is_ascii());
            assert!(!display_kind_label(Lang::En, kind).is_empty());
        }
        assert_eq!(display_kind_label(Lang::En, "物理屏"), "");
        assert_eq!(display_kind_label(Lang::En, "bogus"), "");

        for ctl in [
            "brightness",
            "contrast",
            "hue",
            "saturation",
            "sharpness",
            "gamma",
            "white_balance",
            "backlight",
            "gain",
            "anti_flicker",
            "exposure",
            "focus",
            "zoom",
        ] {
            assert!(!camera_control_label(Lang::Zh, ctl).is_empty());
            assert!(camera_control_label(Lang::En, ctl).is_ascii());
        }
        assert_eq!(camera_control_label(Lang::En, "亮度"), "");

        for reason in [
            "watch_only",
            "no_session",
            "need_session",
            "virtual_unsupported",
            "no_virtual_support",
            "in_super_screen",
            "display_limit",
            "virtual_limit",
            "no_video_track",
            "not_ready",
            "busy",
            "switching",
            "cam_in_use",
            "cam_privacy_denied",
            "cam_not_found",
            "cam_removed",
            "cam_no_mode",
            "cam_open_failed",
            "cam_read_failed",
            "cam_not_allowed",
        ] {
            let z = display_unavailable_reason(Lang::Zh, reason);
            let e = display_unavailable_reason(Lang::En, reason);
            assert!(!z.is_empty(), "ZH reason {reason} empty");
            assert!(e.is_ascii(), "EN reason {reason} non-ASCII: {e}");
            assert_ne!(z, e, "reason {reason} should be localized");
        }
        assert_eq!(display_unavailable_reason(Lang::En, ""), "");
        assert_eq!(display_unavailable_reason(Lang::Zh, ""), "");
        assert_eq!(
            display_unavailable_reason(Lang::Zh, "no_virtual_support"),
            "对端未开放虚拟屏"
        );
        assert_eq!(
            display_unavailable_reason(Lang::Zh, "in_super_screen"),
            "超级屏中不可用"
        );
        assert_ne!(
            display_unavailable_reason(Lang::En, "unknown_code"),
            "",
            "unknown non-empty codes get generic fallback"
        );

        for status in [
            "online",
            "offline",
            "connecting",
            "reconnecting",
            "connected",
            "disconnected",
        ] {
            assert!(!control_status_text(Lang::Zh, status).is_empty());
            assert!(control_status_text(Lang::En, status).is_ascii());
        }
        assert_eq!(control_status_text(Lang::Zh, "在线"), "");
    }

    #[test]
    fn new_theme_language_a11y_entries_and_key_display_labels_exist() {
        let s = settings_t(Lang::Zh);
        assert_eq!(s.appearance_theme, "外观主题");
        assert_eq!(s.theme_system, "跟随系统");
        assert_eq!(s.theme_dark, "深色");
        assert_eq!(s.theme_light, "浅色");
        assert_eq!(s.ui_language, "界面语言");
        assert_eq!(s.lang_zh_cn, "简体中文");
        assert_eq!(s.lang_en, "English");
        assert_eq!(s.touchpad_sensitivity, "触控板灵敏度");
        assert_eq!(s.natural_scroll, "自然滚动（Mac 方向）");
        assert_eq!(s.scroll_direction_note.len() > 0, true);
        assert_eq!(s.background_remote_audio, "后台保留远端声音");
        assert_eq!(
            s.touch_explore_direct_touch,
            "辅助服务触摸探索下允许直接触控远端"
        );
        assert!(!s.touch_explore_isolation_note.is_empty());
        assert_eq!(s.open_source_font_license, "开源字体许可");

        let en_s = settings_t(Lang::En);
        assert_eq!(en_s.appearance_theme, "Appearance theme");
        assert_eq!(en_s.theme_system, "Follow system");
        assert_eq!(en_s.lang_zh_cn, "Simplified Chinese");
        assert_eq!(en_s.natural_scroll, "Natural scrolling (Mac direction)");

        let d = display_t(Lang::Zh);
        assert_eq!(d.super_screen_section, "超级屏");
        assert_eq!(d.create_virtual_screen, "创建虚拟屏幕");
        assert_eq!(d.exit_super_screen, "退出超级屏");
        assert_eq!(d.watch, "观看");
        assert_eq!(d.pip_short, "小窗");
        assert_eq!(d.open_camera, "打开摄像头");
        assert_eq!(d.brightness, "亮度");
        assert_eq!(d.saturation, "饱和度");
        assert_eq!(display_t(Lang::En).apply_resolution, "Apply resolution");
        assert!(fmt_resolution_wh(Lang::Zh, 1920, 1080).contains('×'));
        assert!(fmt_resolution_wh(Lang::En, 1920, 1080).contains('x'));

        let c = controls_t(Lang::Zh);
        assert_eq!(c.online, "在线");
        assert_eq!(c.offline, "离线");
        assert_eq!(c.status, "状态");
        assert_eq!(c.version, "版本");
        assert_eq!(c.note, "备注");
        assert_eq!(controls_t(Lang::En).online, "Online");
    }
}

pub fn fmt_limit_short(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("上限 {}", p0),
        Lang::En => format!("Max {}", p0),
    }
}

pub fn fmt_sensitivity_ratio(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("灵敏度 {:.2}×", p0),
        Lang::En => format!("Sensitivity {:.2}x", p0),
    }
}

pub fn fmt_screen_current_mode_dpi(
    lang: Lang,
    p0: impl std::fmt::Display,
    p1: impl std::fmt::Display,
    p2: impl std::fmt::Display,
    p3: impl std::fmt::Display,
) -> String {
    match lang {
        Lang::Zh => format!("{} · 当前 {} × {} · DPI {}", p0, p1, p2, p3),
        Lang::En => format!("{} - current {} x {} - DPI {}", p0, p1, p2, p3),
    }
}

pub fn fmt_recommended_suffix(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("（推荐 {}）", p0),
        Lang::En => format!("(Recommended {})", p0),
    }
}

pub fn fmt_link_unusable(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("链接无法使用：{}", p0),
        Lang::En => format!("Link cannot be used: {}", p0),
    }
}
