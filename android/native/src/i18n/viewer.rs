//! Viewer, operations panel, session audio/action, annotation, control capsule,
//! and accessibility strings for the Android controller.
//!
//! Pure `std` (`use super::Lang;` only) so host tests and `tools/ui-preview` can
//! compile it standalone. Protocol refusal reasons are matched by ASCII wire
//! `reason` codes (`control_refusal_reason`), never by comparing translated text.

use super::Lang;

/// Strings painted by `ui/viewer.rs`, zoom presets (`ui/viewport.rs`), key chips
/// (`ui/keys.rs`), and viewer overlay mouse-key / gesture widgets (W-07).
///
/// Touchpad mode name itself lives in `PanelsText::mode_trackpad` (one home).
#[derive(Clone, Copy, Debug)]
pub struct ViewerText {
    pub back: &'static str,
    pub reconnect: &'static str,
    pub collapse: &'static str,
    pub expand_tools: &'static str,
    pub operations: &'static str,
    pub keyboard: &'static str,
    pub shortcuts: &'static str,
    pub shortcut_modifiers_hint: &'static str,
    pub key_esc: &'static str,
    pub key_tab: &'static str,
    pub key_left: &'static str,
    pub key_up: &'static str,
    pub key_down: &'static str,
    pub key_right: &'static str,
    pub key_enter: &'static str,
    pub key_backspace: &'static str,
    pub key_delete: &'static str,
    pub key_print_screen: &'static str,
    pub key_context_menu: &'static str,
    pub key_ctrl: &'static str,
    pub key_alt: &'static str,
    pub key_shift: &'static str,
    pub key_win: &'static str,
    pub connecting: &'static str,
    pub connecting_dots: &'static str,
    pub waiting_remote_picture: &'static str,
    pub remote_picture: &'static str,
    pub word_controlling: &'static str,
    pub word_asking: &'static str,
    pub word_watching: &'static str,
    pub view_only: &'static str,
    pub no_shared_control: &'static str,
    pub other_participant_controlling: &'static str,
    pub control_not_shared_short: &'static str,
    pub zoom_fit: &'static str,
    pub zoom_detail: &'static str,
    pub zoom_fine: &'static str,
    pub reset_zoom: &'static str,
    pub zoom_reset: &'static str,
    pub zoom_hint_trackpad: &'static str,
    pub zoom_hint_direct: &'static str,
    pub leave_session: &'static str,
    pub limit_label: &'static str,
    pub readout_display: &'static str,
    pub readout_local: &'static str,
    pub readout_cursor: &'static str,
    pub readout_full: &'static str,
    pub negotiating: &'static str,
    pub screen_mouse_keys: &'static str,
    pub mouse_left: &'static str,
    pub mouse_middle: &'static str,
    pub mouse_right: &'static str,
    pub mouse_hold_left: &'static str,
    pub mouse_release_left: &'static str,
    pub mouse_click: &'static str,
    pub three_finger_keyboard: &'static str,
    pub double_tap_drag: &'static str,
    pub long_press_no_mouse: &'static str,
    pub mic_up_active: &'static str,
    pub mic_starting: &'static str,
    pub mic_perm_pending: &'static str,
    pub mic_muted_tap: &'static str,
    pub control_resuming: &'static str,
    pub status_not_connected: &'static str,
    pub control_denied_short: &'static str,
    pub control_tap_release: &'static str,
    pub watch_tap_request_control: &'static str,
    pub stream_recovering: &'static str,
    pub not_connected_no_control: &'static str,
    pub control_request_denied: &'static str,
    pub screen_orientation: &'static str,
    pub lock_landscape: &'static str,
    pub lock_portrait: &'static str,
    pub mouse_buttons_title: &'static str,
    pub mouse_hold: &'static str,
}

pub const VIEWER_ZH: ViewerText = ViewerText {
    back: "返回",
    reconnect: "重连",
    collapse: "收起",
    expand_tools: "展开工具",
    operations: "操作",
    keyboard: "键盘",
    shortcuts: "快捷键",
    shortcut_modifiers_hint: "点亮修饰键以组合",
    key_esc: "Esc",
    key_tab: "Tab",
    key_left: "←",
    key_up: "↑",
    key_down: "↓",
    key_right: "→",
    key_enter: "回车",
    key_backspace: "退格",
    key_delete: "Del",
    key_print_screen: "PrtSc",
    key_context_menu: "右键",
    key_ctrl: "Ctrl",
    key_alt: "Alt",
    key_shift: "Shift",
    key_win: "Win",
    connecting: "正在连接",
    connecting_dots: "正在连接…",
    waiting_remote_picture: "等待远端画面…",
    remote_picture: "远端画面",
    word_controlling: "控制中",
    word_asking: "请求中…",
    word_watching: "观看中",
    view_only: "仅观看",
    no_shared_control: "这台设备没有共享键鼠控制",
    other_participant_controlling: "其他参与者正在控制",
    control_not_shared_short: "未共享键鼠控制",
    zoom_fit: "全图",
    zoom_detail: "2.5×",
    zoom_fine: "4×",
    reset_zoom: "还原缩放",
    zoom_reset: "还原",
    zoom_hint_trackpad: "以光标为中心捏合缩放 · 双指轻点右键 · 点胶囊还原",
    zoom_hint_direct: "单指平移画面 · 双击按住拖远端 · 长按右键",
    leave_session: "断开连接",
    limit_label: "上限",
    readout_display: "显示",
    readout_local: "本机",
    readout_cursor: "光标",
    readout_full: "全图",
    negotiating: "正在协商",
    screen_mouse_keys: "屏幕鼠标键",
    mouse_left: "左键",
    mouse_middle: "中键",
    mouse_right: "右键",
    mouse_hold_left: "按住左键",
    mouse_release_left: "松开左键",
    mouse_click: "单击",
    three_finger_keyboard: "三指轻点呼出/收起键盘",
    double_tap_drag: "双击拖动（无拖移锁定）",
    long_press_no_mouse: "长按不触发鼠标键",
    mic_up_active: "麦克风上行中·点按关",
    mic_starting: "麦克风开启中…",
    mic_perm_pending: "麦克风待授权·取消",
    mic_muted_tap: "已静音·点按取消",
    control_resuming: "恢复中…",
    status_not_connected: "未连接",
    control_denied_short: "被拒",
    control_tap_release: "控制中 · 点击交还",
    watch_tap_request_control: "仅观看 · 申请控制",
    stream_recovering: "传输恢复中…",
    not_connected_no_control: "未连接 · 控制不可用",
    control_request_denied: "控制权被拒",
    screen_orientation: "屏幕方向",
    lock_landscape: "锁定横屏",
    lock_portrait: "锁定竖屏",
    mouse_buttons_title: "鼠标键",
    mouse_hold: "按住",
};

pub const VIEWER_EN: ViewerText = ViewerText {
    back: "Back",
    reconnect: "Reconnect",
    collapse: "Collapse",
    expand_tools: "Expand tools",
    operations: "Actions",
    keyboard: "Keyboard",
    shortcuts: "Shortcuts",
    shortcut_modifiers_hint: "Tap modifiers to combine",
    key_esc: "Esc",
    key_tab: "Tab",
    key_left: "Left",
    key_up: "Up",
    key_down: "Down",
    key_right: "Right",
    key_enter: "Enter",
    key_backspace: "Backspace",
    key_delete: "Del",
    key_print_screen: "PrtSc",
    key_context_menu: "Menu",
    key_ctrl: "Ctrl",
    key_alt: "Alt",
    key_shift: "Shift",
    key_win: "Win",
    connecting: "Connecting",
    connecting_dots: "Connecting...",
    waiting_remote_picture: "Waiting for remote picture...",
    remote_picture: "Remote picture",
    word_controlling: "Controlling",
    word_asking: "Requesting...",
    word_watching: "Viewing",
    view_only: "View only",
    no_shared_control: "This device does not share keyboard and mouse control",
    other_participant_controlling: "Another participant is controlling",
    control_not_shared_short: "Control not shared",
    zoom_fit: "Fit",
    zoom_detail: "2.5x",
    zoom_fine: "4x",
    reset_zoom: "Reset zoom",
    zoom_reset: "Reset",
    zoom_hint_trackpad: "Pinch to zoom around cursor - Two-finger tap for right click - Tap pill to reset",
    zoom_hint_direct: "One-finger pan - Double-tap and hold to drag remote - Long press for right click",
    leave_session: "Disconnect session",
    limit_label: "Limit",
    readout_display: "Display",
    readout_local: "Local",
    readout_cursor: "Cursor",
    readout_full: "Full view",
    negotiating: "Negotiating",
    screen_mouse_keys: "On-screen mouse buttons",
    mouse_left: "Left button",
    mouse_middle: "Middle button",
    mouse_right: "Right button",
    mouse_hold_left: "Hold left button",
    mouse_release_left: "Release left button",
    mouse_click: "Click",
    three_finger_keyboard: "Three-finger tap to show or hide keyboard",
    double_tap_drag: "Double-tap and drag (no drag lock)",
    long_press_no_mouse: "Long press does not trigger mouse buttons",
    mic_up_active: "Mic on (tap to turn off)",
    mic_starting: "Starting microphone...",
    mic_perm_pending: "Mic permission pending (tap to cancel)",
    mic_muted_tap: "Muted (tap to unmute)",
    control_resuming: "Resuming...",
    status_not_connected: "Not connected",
    control_denied_short: "Denied",
    control_tap_release: "Controlling - tap to release",
    watch_tap_request_control: "View only - request control",
    stream_recovering: "Recovering stream...",
    not_connected_no_control: "Not connected - control unavailable",
    control_request_denied: "Control request denied",
    screen_orientation: "Screen orientation",
    lock_landscape: "Lock landscape",
    lock_portrait: "Lock portrait",
    mouse_buttons_title: "Mouse buttons",
    mouse_hold: "Hold",
};

pub const fn viewer_t(lang: Lang) -> &'static ViewerText {
    match lang {
        Lang::Zh => &VIEWER_ZH,
        Lang::En => &VIEWER_EN,
    }
}

/// Strings from `ui/panels.rs`, `ui/gesture.rs` mode labels, `ui/transport.rs`
/// quality tiers offered in the panel strip, and touchpad settings (W-07).
#[derive(Clone, Copy, Debug)]
pub struct PanelsText {
    pub operations_panel_title: &'static str,
    pub section_control_input: &'static str,
    pub section_zoom: &'static str,
    pub section_gestures: &'static str,
    pub section_display: &'static str,
    pub section_tools: &'static str,
    pub section_session: &'static str,
    pub mode_direct: &'static str,
    pub mode_trackpad: &'static str,
    pub mode_direct_hint: &'static str,
    pub mode_trackpad_hint: &'static str,
    pub typing_direct: &'static str,
    pub typing_segment: &'static str,
    pub typing_direct_note: &'static str,
    pub typing_segment_note: &'static str,
    pub smart_gestures: &'static str,
    pub two_finger_right: &'static str,
    pub haptics: &'static str,
    pub watch_settings: &'static str,
    pub reconnect: &'static str,
    pub audio: &'static str,
    pub screens: &'static str,
    pub cameras: &'static str,
    pub display_tools: &'static str,
    pub annotate: &'static str,
    pub files: &'static str,
    pub close: &'static str,
    pub tier_auto: &'static str,
    pub tier_low: &'static str,
    pub tier_standard: &'static str,
    pub tier_high: &'static str,
    pub tier_ultra: &'static str,
    pub tier_custom: &'static str,
    pub natural_scroll_mac: &'static str,
    pub natural_scroll_desc: &'static str,
    pub natural_scroll_default_desc: &'static str,
    pub sensitivity: &'static str,
}

pub const PANELS_ZH: PanelsText = PanelsText {
    operations_panel_title: "操作面板",
    section_control_input: "控制与输入",
    section_zoom: "画面缩放",
    section_gestures: "双指与反馈",
    section_display: "显示",
    section_tools: "设备与工具",
    section_session: "会话",
    mode_direct: "直接触控",
    mode_trackpad: "触控板",
    mode_direct_hint: "切换到触控板",
    mode_trackpad_hint: "切换到直接触控",
    typing_direct: "直输",
    typing_segment: "整段输入",
    typing_direct_note: "键盘直接打到远端，不经过本机输入框",
    typing_segment_note: "在输入框里写好再整段发送",
    smart_gestures: "智能双指",
    two_finger_right: "双指右键",
    haptics: "震动反馈",
    watch_settings: "观看设置",
    reconnect: "重新连接",
    audio: "声音",
    screens: "屏幕/小窗",
    cameras: "摄像头",
    display_tools: "显示/拓扑",
    annotate: "画笔标注",
    files: "文件传输",
    close: "断开连接",
    tier_auto: "自动",
    tier_low: "流畅",
    tier_standard: "高清",
    tier_high: "超清",
    tier_ultra: "原画",
    tier_custom: "自定义",
    natural_scroll_mac: "自然滚动方向（Mac 风格）",
    natural_scroll_desc: "自然滚动：内容随手指方向移动",
    natural_scroll_default_desc: "默认方向：手指上滑页面下滚",
    sensitivity: "灵敏度",
};

pub const PANELS_EN: PanelsText = PanelsText {
    operations_panel_title: "Operations",
    section_control_input: "Control and input",
    section_zoom: "Picture zoom",
    section_gestures: "Gestures and haptics",
    section_display: "Display",
    section_tools: "Device and tools",
    section_session: "Session",
    mode_direct: "Direct touch",
    mode_trackpad: "Trackpad",
    mode_direct_hint: "Switch to trackpad",
    mode_trackpad_hint: "Switch to direct touch",
    typing_direct: "Direct typing",
    typing_segment: "Type and send",
    typing_direct_note: "Keyboard types directly on the remote host, bypassing a local input box",
    typing_segment_note: "Write in an input box, then send it all at once",
    smart_gestures: "Smart two-finger gestures",
    two_finger_right: "Two-finger right click",
    haptics: "Haptic feedback",
    watch_settings: "Viewing settings",
    reconnect: "Reconnect",
    audio: "Sound",
    screens: "Screens/PiP",
    cameras: "Cameras",
    display_tools: "Display/Topology",
    annotate: "Pen annotation",
    files: "File transfer",
    close: "Disconnect",
    tier_auto: "Auto",
    tier_low: "Smooth",
    tier_standard: "High",
    tier_high: "Ultra",
    tier_ultra: "Original",
    tier_custom: "Custom",
    natural_scroll_mac: "Natural scroll direction (Mac style)",
    natural_scroll_desc: "Natural scrolling: content moves with your fingers",
    natural_scroll_default_desc: "Default direction: finger swipes up, page scrolls down",
    sensitivity: "Sensitivity",
};

pub const fn panels_t(lang: Lang) -> &'static PanelsText {
    match lang {
        Lang::Zh => &PANELS_ZH,
        Lang::En => &PANELS_EN,
    }
}

/// Audio panel, cross-page session action notices, and action failure tips
/// from `session_actions.rs` (clipboard card copy belongs to clipboard i18n).
#[derive(Clone, Copy, Debug)]
pub struct SessionText {
    pub audio_panel_title: &'static str,
    pub mute: &'static str,
    pub unmute: &'static str,
    pub status_muted: &'static str,
    pub status_playing: &'static str,
    pub status_waiting_audio: &'static str,
    pub status_paused: &'static str,
    pub volume: &'static str,
    pub host_volume: &'static str,
    pub desktop_audio_label: &'static str,
    pub listen_mic: &'static str,
    pub listen_mic_short: &'static str,
    pub stop_listen_mic: &'static str,
    pub mic_uplink: &'static str,
    pub mic_enable: &'static str,
    pub mic_disable: &'static str,
    pub mic_label: &'static str,
    pub mic_capturing: &'static str,
    pub mic_waiting: &'static str,
    pub mic_off: &'static str,
    pub mic_remote_receiving: &'static str,
    pub mic_not_configured_hint: &'static str,
    pub mic_error_label: &'static str,
    pub cinema_live: &'static str,
    pub cinema_next_connect: &'static str,
    pub audio_connect_hint: &'static str,
    pub all_files_settings_failed: &'static str,
    pub all_files_return_hint: &'static str,
    pub action_failed: &'static str,
    pub connect_failed: &'static str,
    pub ime_open_failed: &'static str,
    pub mic_setting_failed: &'static str,
    pub audio_setting_failed: &'static str,
    pub screen_switch_failed: &'static str,
}

pub const SESSION_ZH: SessionText = SessionText {
    audio_panel_title: "声音",
    mute: "静音",
    unmute: "取消静音",
    status_muted: "已静音",
    status_playing: "正在播放",
    status_waiting_audio: "等待音频流",
    status_paused: "已暂停",
    volume: "音量",
    host_volume: "被控音量",
    desktop_audio_label: "桌面声音",
    listen_mic: "收听被控端麦克风",
    listen_mic_short: "收听被控麦克风",
    stop_listen_mic: "停止收听被控端麦克风",
    mic_uplink: "手机麦克风上行",
    mic_enable: "开启手机麦克风（发送给被控端）",
    mic_disable: "关闭手机麦克风（停止发送）",
    mic_label: "麦克风",
    mic_capturing: "正在采集",
    mic_waiting: "等待开启",
    mic_off: "已关闭",
    mic_remote_receiving: "被控端正在接收",
    mic_not_configured_hint: "提示：被控端尚未为本会话协商麦克风编码参数时无法开启麦克风。",
    mic_error_label: "麦克风错误",
    cinema_live: "影院模式（音画同步优先平滑，延迟略高）",
    cinema_next_connect: "影院模式（下次连接生效）",
    audio_connect_hint: "连接建立后可收听被控端麦克风、开启手机麦克风或调整音量。",
    all_files_settings_failed: "无法打开系统所有文件权限设置，请在系统设置中手动授予。",
    all_files_return_hint: "授权完成后请返回本应用查看效果。",
    action_failed: "操作失败",
    connect_failed: "连接失败",
    ime_open_failed: "无法打开系统输入法",
    mic_setting_failed: "麦克风切换失败，请重试",
    audio_setting_failed: "声音设置失败，请重试",
    screen_switch_failed: "切换画面失败，请重试",
};

pub const SESSION_EN: SessionText = SessionText {
    audio_panel_title: "Sound",
    mute: "Mute",
    unmute: "Unmute",
    status_muted: "Muted",
    status_playing: "Playing",
    status_waiting_audio: "Waiting for audio stream",
    status_paused: "Paused",
    volume: "Volume",
    host_volume: "Host volume",
    desktop_audio_label: "Desktop audio",
    listen_mic: "Listen to host microphone",
    listen_mic_short: "Listen to host microphone",
    stop_listen_mic: "Stop listening to host microphone",
    mic_uplink: "Phone microphone uplink",
    mic_enable: "Enable phone microphone (send to host)",
    mic_disable: "Disable phone microphone (stop sending)",
    mic_label: "Microphone",
    mic_capturing: "Capturing",
    mic_waiting: "Waiting to start",
    mic_off: "Off",
    mic_remote_receiving: "Host is receiving",
    mic_not_configured_hint: "Note: The microphone cannot be enabled until the host negotiates microphone codec parameters for this session.",
    mic_error_label: "Microphone error",
    cinema_live: "Cinema mode (prioritizes smooth audio-video sync, slightly higher latency)",
    cinema_next_connect: "Cinema mode (applies on next connection)",
    audio_connect_hint: "Once connected, you can listen to the host microphone, turn on the phone microphone, or adjust volume.",
    all_files_settings_failed: "Could not open system All Files Access settings. Please grant it manually in system settings.",
    all_files_return_hint: "Please return to this app after granting permission.",
    action_failed: "Action failed",
    connect_failed: "Connection failed",
    ime_open_failed: "Could not open the system keyboard",
    mic_setting_failed: "Could not switch microphone, please try again",
    audio_setting_failed: "Could not update audio settings, please try again",
    screen_switch_failed: "Could not switch screen, please try again",
};

pub const fn session_t(lang: Lang) -> &'static SessionText {
    match lang {
        Lang::Zh => &SESSION_ZH,
        Lang::En => &SESSION_EN,
    }
}

/// Annotation toolbar strings (`annotation_ui.rs`, `DrawMode::label`, and the
/// six `COLOR_CHOICES` names in their exact source order: red, blue, green,
/// yellow, white, black) plus line width choices.
#[derive(Clone, Copy, Debug)]
pub struct AnnotationText {
    pub title: &'static str,
    pub pen: &'static str,
    pub line: &'static str,
    pub rect: &'static str,
    pub ellipse: &'static str,
    pub eraser: &'static str,
    pub undo: &'static str,
    pub redo: &'static str,
    pub clear: &'static str,
    pub exit_draw: &'static str,
    pub exit_annotation: &'static str,
    pub color_red: &'static str,
    pub color_blue: &'static str,
    pub color_green: &'static str,
    pub color_yellow: &'static str,
    pub color_white: &'static str,
    pub color_black: &'static str,
    pub width_thin: &'static str,
    pub width_medium: &'static str,
    pub width_thick: &'static str,
    pub width_label: &'static str,
    pub current_color_label: &'static str,
    pub toggling: &'static str,
    pub unsupported: &'static str,
    pub unsupported_or_unnegotiated: &'static str,
    pub close: &'static str,
}

pub const ANNOTATION_ZH: AnnotationText = AnnotationText {
    title: "协作画笔",
    pen: "画笔",
    line: "直线",
    rect: "方框",
    ellipse: "椭圆",
    eraser: "橡皮",
    undo: "撤销",
    redo: "重做",
    clear: "清空",
    exit_draw: "退出画笔",
    exit_annotation: "退出标注",
    color_red: "红",
    color_blue: "蓝",
    color_green: "绿",
    color_yellow: "黄",
    color_white: "白",
    color_black: "黑",
    width_thin: "细",
    width_medium: "中",
    width_thick: "粗",
    width_label: "线宽",
    current_color_label: "当前颜色",
    toggling: "正在切换画笔…",
    unsupported: "当前主机不支持协作标注",
    unsupported_or_unnegotiated: "当前主机不支持协作标注或尚未协商 annotation",
    close: "关闭",
};

pub const ANNOTATION_EN: AnnotationText = AnnotationText {
    title: "Collaborative pen",
    pen: "Pen",
    line: "Line",
    rect: "Rectangle",
    ellipse: "Ellipse",
    eraser: "Eraser",
    undo: "Undo",
    redo: "Redo",
    clear: "Clear",
    exit_draw: "Exit drawing",
    exit_annotation: "Exit annotation",
    color_red: "Red",
    color_blue: "Blue",
    color_green: "Green",
    color_yellow: "Yellow",
    color_white: "White",
    color_black: "Black",
    width_thin: "Thin",
    width_medium: "Medium",
    width_thick: "Thick",
    width_label: "Line width",
    current_color_label: "Current color",
    toggling: "Switching drawing mode...",
    unsupported: "This host does not support collaborative annotation",
    unsupported_or_unnegotiated: "Collaborative annotation is not supported by this host or annotation was not negotiated",
    close: "Close",
};

pub const fn annotation_t(lang: Lang) -> &'static AnnotationText {
    match lang {
        Lang::Zh => &ANNOTATION_ZH,
        Lang::En => &ANNOTATION_EN,
    }
}

/// Color chip names in `COLOR_CHOICES` order (6 entries).
pub const fn annotation_color_names(lang: Lang) -> [&'static str; 6] {
    let t = annotation_t(lang);
    [
        t.color_red,
        t.color_blue,
        t.color_green,
        t.color_yellow,
        t.color_white,
        t.color_black,
    ]
}

/// Persistent control-state capsule strings for W-11/W-12.
#[derive(Clone, Copy, Debug)]
pub struct ControlCapsuleText {
    pub controlling: &'static str,
    pub view_only: &'static str,
    pub request_control: &'static str,
    pub release_control: &'static str,
    pub acquiring_control: &'static str,
    pub control_unavailable: &'static str,
    pub retry_request: &'static str,
    pub other_controlling: &'static str,
    pub no_control_permission: &'static str,
    pub transport_recovering: &'static str,
    pub view_reason: &'static str,
    pub exit_viewing_disconnect: &'static str,
}

pub const CONTROL_CAPSULE_ZH: ControlCapsuleText = ControlCapsuleText {
    controlling: "控制中",
    view_only: "仅观看",
    request_control: "申请控制",
    release_control: "交还控制",
    acquiring_control: "正在获取控制权…",
    control_unavailable: "控制权不可用",
    retry_request: "重试申请",
    other_controlling: "他人正在控制",
    no_control_permission: "无控制权限",
    transport_recovering: "传输恢复中，正在恢复控制权",
    view_reason: "查看原因",
    exit_viewing_disconnect: "退出观看（断开会话）",
};

pub const CONTROL_CAPSULE_EN: ControlCapsuleText = ControlCapsuleText {
    controlling: "Controlling",
    view_only: "View only",
    request_control: "Request control",
    release_control: "Give back control",
    acquiring_control: "Acquiring control...",
    control_unavailable: "Control unavailable",
    retry_request: "Retry request",
    other_controlling: "Someone else is controlling",
    no_control_permission: "No control permission",
    transport_recovering: "Transport recovering; restoring control",
    view_reason: "View reason",
    exit_viewing_disconnect: "Exit viewing (disconnect session)",
};

pub const fn control_capsule_t(lang: Lang) -> &'static ControlCapsuleText {
    match lang {
        Lang::Zh => &CONTROL_CAPSULE_ZH,
        Lang::En => &CONTROL_CAPSULE_EN,
    }
}

/// Accessibility action panel labels and node state descriptions (W-14 P4).
/// No label contains the word for a UI button type; all express an action or state.
#[derive(Clone, Copy, Debug)]
pub struct A11yText {
    pub panel_title: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub reset_zoom: &'static str,
    pub remote_left_click: &'static str,
    pub remote_right_click: &'static str,
    pub remote_left_double_click: &'static str,
    pub show_keyboard: &'static str,
    pub hide_keyboard: &'static str,
    pub press_esc: &'static str,
    pub press_tab: &'static str,
    pub control_required_hint: &'static str,
    pub view_only_local_zoom_hint: &'static str,
    pub show_password: &'static str,
    pub hide_password: &'static str,
    pub open_menu: &'static str,
    pub expand_details: &'static str,
    pub collapse_details: &'static str,
    pub close_notification: &'static str,
    pub mic_uplink_active: &'static str,
    pub mic_enabling: &'static str,
    pub muted_unmute_hint: &'static str,
    pub return_full_picture: &'static str,
    pub current_zoom: &'static str,
    pub pan_left: &'static str,
    pub pan_right: &'static str,
    pub pan_up: &'static str,
    pub pan_down: &'static str,
    pub picture_label: &'static str,
}

pub const A11Y_ZH: A11yText = A11yText {
    panel_title: "无障碍动作",
    zoom_in: "放大画面",
    zoom_out: "缩小画面",
    reset_zoom: "复位缩放",
    remote_left_click: "远端左键单击",
    remote_right_click: "远端右键单击",
    remote_left_double_click: "远端左键双击",
    show_keyboard: "呼出键盘",
    hide_keyboard: "收起键盘",
    press_esc: "按 Esc",
    press_tab: "按 Tab",
    control_required_hint: "当前无控制权，申请控制后可用",
    view_only_local_zoom_hint: "仅观看模式可本地缩放",
    show_password: "显示密码",
    hide_password: "隐藏密码",
    open_menu: "打开菜单",
    expand_details: "展开详情",
    collapse_details: "收起详情",
    close_notification: "关闭通知",
    mic_uplink_active: "麦克风正在上行，点击关闭",
    mic_enabling: "麦克风开启中，点击取消",
    muted_unmute_hint: "已静音，点击取消静音",
    return_full_picture: "点击返回全图",
    current_zoom: "当前倍率",
    pan_left: "查看画面左侧",
    pan_right: "查看画面右侧",
    pan_up: "查看画面顶部",
    pan_down: "查看画面底部",
    picture_label: "远端画面",
};

pub const A11Y_EN: A11yText = A11yText {
    panel_title: "Accessibility actions",
    zoom_in: "Zoom in on picture",
    zoom_out: "Zoom out on picture",
    reset_zoom: "Reset zoom",
    remote_left_click: "Remote left click",
    remote_right_click: "Remote right click",
    remote_left_double_click: "Remote left double-click",
    show_keyboard: "Show keyboard",
    hide_keyboard: "Hide keyboard",
    press_esc: "Press Esc",
    press_tab: "Press Tab",
    control_required_hint: "Currently unavailable without control; request control first",
    view_only_local_zoom_hint: "Local zoom is available in view-only mode",
    show_password: "Show password",
    hide_password: "Hide password",
    open_menu: "Open menu",
    expand_details: "Expand details",
    collapse_details: "Collapse details",
    close_notification: "Close notification",
    mic_uplink_active: "Microphone is sending audio; tap to turn off",
    mic_enabling: "Microphone is turning on; tap to cancel",
    muted_unmute_hint: "Muted; tap to unmute",
    return_full_picture: "Tap to return to full picture",
    current_zoom: "Current zoom level",
    pan_left: "Pan view left",
    pan_right: "Pan view right",
    pan_up: "Pan view up",
    pan_down: "Pan view down",
    picture_label: "Remote picture",
};

pub const fn a11y_t(lang: Lang) -> &'static A11yText {
    match lang {
        Lang::Zh => &A11Y_ZH,
        Lang::En => &A11Y_EN,
    }
}

/// Translate a `ControlTurn` refusal wire `reason` code (`not_allowed`, `held`,
/// `shared`, `declined`, `unavailable`) into a user-readable sentence. Unknown
/// codes return a generic fallback and never panic.
pub fn control_refusal_reason(lang: Lang, code: &str) -> &'static str {
    match (lang, code.trim()) {
        (Lang::Zh, "not_allowed") => "你没有这台设备的键鼠控制权限",
        (Lang::Zh, "held") => "他人正在控制，对方释放控制权后才能获取键鼠控制",
        (Lang::Zh, "shared") => "多人会话中不自动获取控制权",
        (Lang::Zh, "declined") => "被控端未同意本次控制请求",
        (Lang::Zh, "unavailable") => "本次连接无法控制",
        (Lang::En, "not_allowed") => "You do not have permission to control this device",
        (Lang::En, "held") => "Someone else is controlling; ask them to release control first",
        (Lang::En, "shared") => "Control is not taken automatically in a shared session",
        (Lang::En, "declined") => "The host user declined this control request",
        (Lang::En, "unavailable") => "Control is not available in this session",
        (Lang::Zh, _) => "无法获取键鼠控制权",
        (Lang::En, _) => "Could not acquire keyboard and mouse control",
    }
}

/// `"2.5×"` in Chinese, `"2.5x"` in English (ASCII only).
pub fn fmt_zoom_factor(lang: Lang, zoom: f32) -> String {
    if lang.is_zh() {
        format!("{zoom:.1}×")
    } else {
        format!("{zoom:.1}x")
    }
}

/// Zoom reset pill text: `"2.5× 还原"` / `"2.5x Reset"`.
pub fn fmt_zoom_reset(lang: Lang, zoom: f32) -> String {
    format!(
        "{} {}",
        fmt_zoom_factor(lang, zoom),
        viewer_t(lang).zoom_reset
    )
}

/// Host quality ceiling caption: `"上限 原画"` / `"Limit Original"`.
pub fn fmt_limit(lang: Lang, tier: &str) -> String {
    format!("{} {tier}", viewer_t(lang).limit_label)
}

/// Named holder caption: `"{name} 正在控制"` / `"{name} is controlling"`.
/// For an unnamed holder use `viewer_t(lang).other_participant_controlling`.
pub fn fmt_held_by(lang: Lang, name: &str) -> String {
    if lang.is_zh() {
        format!("{name} 正在控制")
    } else {
        format!("{name} is controlling")
    }
}

/// `"桌面声音：{status}"` / `"Desktop audio: {status}"`.
pub fn fmt_desktop_audio_status(lang: Lang, status: &str) -> String {
    if lang.is_zh() {
        format!("桌面声音：{status}")
    } else {
        format!("Desktop audio: {status}")
    }
}

/// `"麦克风：{status}"` / `"Microphone: {status}"`.
pub fn fmt_mic_status(lang: Lang, status: &str) -> String {
    if lang.is_zh() {
        format!("麦克风：{status}")
    } else {
        format!("Microphone: {status}")
    }
}

/// `"麦克风错误：{error}"` / `"Microphone error: {error}"`.
pub fn fmt_mic_error(lang: Lang, error: &str) -> String {
    if lang.is_zh() {
        format!("麦克风错误：{error}")
    } else {
        format!("Microphone error: {error}")
    }
}

/// `"操作失败：{error}"` / `"Action failed: {error}"`.
pub fn fmt_action_failed(lang: Lang, error: &str) -> String {
    if lang.is_zh() {
        format!("操作失败：{error}")
    } else {
        format!("Action failed: {error}")
    }
}

/// `"连接失败：{error}"` / `"Connection failed: {error}"`.
pub fn fmt_connect_failed(lang: Lang, error: &str) -> String {
    if lang.is_zh() {
        format!("连接失败：{error}")
    } else {
        format!("Connection failed: {error}")
    }
}

/// `"当前颜色：{色名}"` / `"Current color: {name}"`.
pub fn fmt_current_color(lang: Lang, color_name: &str) -> String {
    if lang.is_zh() {
        format!("当前颜色：{color_name}")
    } else {
        format!("Current color: {color_name}")
    }
}

/// `"线宽 {label}"` / `"Line width {label}"` hover label for width chips.
pub fn fmt_line_width(lang: Lang, width_label: &str) -> String {
    format!("{} {width_label}", annotation_t(lang).width_label)
}

/// A11y action label: `"连接 {device}"` / `"Connect to {device}"`.
pub fn fmt_connect_device(lang: Lang, device: &str) -> String {
    if lang.is_zh() {
        format!("连接 {device}")
    } else {
        format!("Connect to {device}")
    }
}

/// A11y action label: `"进入目录 {name}"` / `"Enter directory {name}"`.
pub fn fmt_enter_dir(lang: Lang, name: &str) -> String {
    if lang.is_zh() {
        format!("进入目录 {name}")
    } else {
        format!("Enter directory {name}")
    }
}

/// A11y action label: `"删除 {name}"` / `"Delete {name}"`.
pub fn fmt_delete(lang: Lang, name: &str) -> String {
    if lang.is_zh() {
        format!("删除 {name}")
    } else {
        format!("Delete {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exhaustive struct destructuring (no `..`) fails compilation if any field
    // is omitted from the list, and both arrays share one identifier list so
    // their field order is identical by construction.
    macro_rules! field_arrays {
        ($zh:expr, $en:expr, $ty:ident { $($field:ident),+ $(,)? }) => {{
            let $ty { $($field),+ } = $zh;
            let zh_fields = [$($field),+];
            let $ty { $($field),+ } = $en;
            let en_fields = [$($field),+];
            (zh_fields, en_fields)
        }};
    }

    fn check_pair(name: &str, zh: &[&str], en: &[&str]) {
        assert_eq!(zh.len(), en.len(), "{name}: ZH/EN field count mismatch");
        for (i, (z, e)) in zh.iter().zip(en.iter()).enumerate() {
            assert!(!z.trim().is_empty(), "{name}[{i}]: ZH string is empty");
            assert!(!e.trim().is_empty(), "{name}[{i}]: EN string is empty");
            assert!(e.is_ascii(), "{name}[{i}]: EN string is not ASCII: {e}");
        }
    }

    #[test]
    fn viewer_struct_fields_match_and_english_is_ascii() {
        let (zh, en) = field_arrays!(
            VIEWER_ZH,
            VIEWER_EN,
            ViewerText {
                back,
                reconnect,
                collapse,
                expand_tools,
                operations,
                keyboard,
                shortcuts,
                shortcut_modifiers_hint,
                key_esc,
                key_tab,
                key_left,
                key_up,
                key_down,
                key_right,
                key_enter,
                key_backspace,
                key_delete,
                key_print_screen,
                key_context_menu,
                key_ctrl,
                key_alt,
                key_shift,
                key_win,
                connecting,
                connecting_dots,
                waiting_remote_picture,
                remote_picture,
                word_controlling,
                word_asking,
                word_watching,
                view_only,
                no_shared_control,
                other_participant_controlling,
                control_not_shared_short,
                zoom_fit,
                zoom_detail,
                zoom_fine,
                reset_zoom,
                zoom_reset,
                zoom_hint_trackpad,
                zoom_hint_direct,
                leave_session,
                limit_label,
                readout_display,
                readout_local,
                readout_cursor,
                readout_full,
                negotiating,
                screen_mouse_keys,
                mouse_left,
                mouse_middle,
                mouse_right,
                mouse_hold_left,
                mouse_release_left,
                mouse_click,
                three_finger_keyboard,
                double_tap_drag,
                long_press_no_mouse,
                mic_up_active,
                mic_starting,
                mic_perm_pending,
                mic_muted_tap,
                control_resuming,
                status_not_connected,
                control_denied_short,
                control_tap_release,
                watch_tap_request_control,
                stream_recovering,
                not_connected_no_control,
                control_request_denied,
                screen_orientation,
                lock_landscape,
                lock_portrait,
                mouse_buttons_title,
                mouse_hold,
            }
        );
        assert_eq!(zh.len(), 75);
        check_pair("ViewerText", &zh, &en);
        assert_eq!(VIEWER_ZH.zoom_detail, "2.5×");
        assert_eq!(VIEWER_EN.zoom_detail, "2.5x");
        assert_eq!(VIEWER_ZH.zoom_fine, "4×");
        assert_eq!(VIEWER_EN.zoom_fine, "4x");
    }

    #[test]
    fn panels_struct_fields_match_and_english_is_ascii() {
        let (zh, en) = field_arrays!(
            PANELS_ZH,
            PANELS_EN,
            PanelsText {
                operations_panel_title,
                section_control_input,
                section_zoom,
                section_gestures,
                section_display,
                section_tools,
                section_session,
                mode_direct,
                mode_trackpad,
                mode_direct_hint,
                mode_trackpad_hint,
                typing_direct,
                typing_segment,
                typing_direct_note,
                typing_segment_note,
                smart_gestures,
                two_finger_right,
                haptics,
                watch_settings,
                reconnect,
                audio,
                screens,
                cameras,
                display_tools,
                annotate,
                files,
                close,
                tier_auto,
                tier_low,
                tier_standard,
                tier_high,
                tier_ultra,
                tier_custom,
                natural_scroll_mac,
                natural_scroll_desc,
                natural_scroll_default_desc,
                sensitivity,
            }
        );
        assert_eq!(zh.len(), 37);
        check_pair("PanelsText", &zh, &en);
    }

    #[test]
    fn session_struct_fields_match_and_english_is_ascii() {
        let (zh, en) = field_arrays!(
            SESSION_ZH,
            SESSION_EN,
            SessionText {
                audio_panel_title,
                mute,
                unmute,
                status_muted,
                status_playing,
                status_waiting_audio,
                status_paused,
                volume,
                host_volume,
                desktop_audio_label,
                listen_mic,
                listen_mic_short,
                stop_listen_mic,
                mic_uplink,
                mic_enable,
                mic_disable,
                mic_label,
                mic_capturing,
                mic_waiting,
                mic_off,
                mic_remote_receiving,
                mic_not_configured_hint,
                mic_error_label,
                cinema_live,
                cinema_next_connect,
                audio_connect_hint,
                all_files_settings_failed,
                all_files_return_hint,
                action_failed,
                connect_failed,
                ime_open_failed,
                mic_setting_failed,
                audio_setting_failed,
                screen_switch_failed,
            }
        );
        assert_eq!(zh.len(), 34);
        check_pair("SessionText", &zh, &en);
    }

    #[test]
    fn annotation_struct_fields_match_and_english_is_ascii() {
        let (zh, en) = field_arrays!(
            ANNOTATION_ZH,
            ANNOTATION_EN,
            AnnotationText {
                title,
                pen,
                line,
                rect,
                ellipse,
                eraser,
                undo,
                redo,
                clear,
                exit_draw,
                exit_annotation,
                color_red,
                color_blue,
                color_green,
                color_yellow,
                color_white,
                color_black,
                width_thin,
                width_medium,
                width_thick,
                width_label,
                current_color_label,
                toggling,
                unsupported,
                unsupported_or_unnegotiated,
                close,
            }
        );
        assert_eq!(zh.len(), 26);
        check_pair("AnnotationText", &zh, &en);
        assert_eq!(
            annotation_color_names(Lang::Zh),
            ["红", "蓝", "绿", "黄", "白", "黑"]
        );
        for name in annotation_color_names(Lang::En) {
            assert!(name.is_ascii(), "color EN not ASCII: {name}");
            assert!(!name.is_empty());
        }
    }

    #[test]
    fn capsule_and_a11y_struct_fields_match_and_english_is_ascii() {
        let (czh, cen) = field_arrays!(
            CONTROL_CAPSULE_ZH,
            CONTROL_CAPSULE_EN,
            ControlCapsuleText {
                controlling,
                view_only,
                request_control,
                release_control,
                acquiring_control,
                control_unavailable,
                retry_request,
                other_controlling,
                no_control_permission,
                transport_recovering,
                view_reason,
                exit_viewing_disconnect,
            }
        );
        assert_eq!(czh.len(), 12);
        check_pair("ControlCapsuleText", &czh, &cen);

        let (azh, aen) = field_arrays!(
            A11Y_ZH,
            A11Y_EN,
            A11yText {
                panel_title,
                zoom_in,
                zoom_out,
                reset_zoom,
                remote_left_click,
                remote_right_click,
                remote_left_double_click,
                show_keyboard,
                hide_keyboard,
                press_esc,
                press_tab,
                control_required_hint,
                view_only_local_zoom_hint,
                show_password,
                hide_password,
                open_menu,
                expand_details,
                collapse_details,
                close_notification,
                mic_uplink_active,
                mic_enabling,
                muted_unmute_hint,
                return_full_picture,
                current_zoom,
                pan_left,
                pan_right,
                pan_up,
                pan_down,
                picture_label,
            }
        );
        assert_eq!(azh.len(), 29);
        check_pair("A11yText", &azh, &aen);
    }

    #[test]
    fn accessors_select_matching_language_tables() {
        assert_eq!(viewer_t(Lang::Zh).back, "返回");
        assert_eq!(viewer_t(Lang::En).back, "Back");
        assert_eq!(panels_t(Lang::Zh).mode_trackpad, "触控板");
        assert_eq!(panels_t(Lang::En).mode_trackpad, "Trackpad");
        assert_eq!(session_t(Lang::Zh).mute, "静音");
        assert_eq!(session_t(Lang::En).mute, "Mute");
        assert_eq!(annotation_t(Lang::Zh).pen, "画笔");
        assert_eq!(annotation_t(Lang::En).pen, "Pen");
        assert_eq!(control_capsule_t(Lang::Zh).controlling, "控制中");
        assert_eq!(control_capsule_t(Lang::En).controlling, "Controlling");
        assert_eq!(a11y_t(Lang::Zh).panel_title, "无障碍动作");
        assert_eq!(a11y_t(Lang::En).panel_title, "Accessibility actions");
    }

    #[test]
    fn formatters_keep_english_ascii_and_include_parameters() {
        for lang in [Lang::Zh, Lang::En] {
            let factor = fmt_zoom_factor(lang, 2.5);
            assert!(factor.contains("2.5"), "{factor}");
            let reset = fmt_zoom_reset(lang, 2.5);
            assert!(reset.contains("2.5"), "{reset}");
            for s in [
                fmt_limit(lang, "Original"),
                fmt_held_by(lang, "Alice"),
                fmt_desktop_audio_status(lang, "Playing"),
                fmt_mic_status(lang, "Capturing"),
                fmt_mic_error(lang, "err42"),
                fmt_action_failed(lang, "err42"),
                fmt_connect_failed(lang, "err42"),
                fmt_current_color(lang, "Red"),
                fmt_line_width(lang, "Thin"),
                fmt_connect_device(lang, "DeviceA"),
                fmt_enter_dir(lang, "dir1"),
                fmt_delete(lang, "item.txt"),
            ] {
                assert!(!s.trim().is_empty(), "empty formatted string for {lang:?}");
            }

            let en_cases: [(String, &str); 15] = [
                (fmt_zoom_factor(Lang::En, 2.5), "2.5"),
                (fmt_zoom_reset(Lang::En, 2.5), "2.5"),
                (fmt_limit(Lang::En, "Original"), "Original"),
                (fmt_held_by(Lang::En, "Alice"), "Alice"),
                (fmt_desktop_audio_status(Lang::En, "Playing"), "Playing"),
                (fmt_mic_status(Lang::En, "Capturing"), "Capturing"),
                (fmt_mic_error(Lang::En, "err42"), "err42"),
                (fmt_action_failed(Lang::En, "err42"), "err42"),
                (fmt_connect_failed(Lang::En, "err42"), "err42"),
                (fmt_current_color(Lang::En, "Red"), "Red"),
                (fmt_line_width(Lang::En, "Thin"), "Thin"),
                (fmt_connect_device(Lang::En, "DeviceA"), "DeviceA"),
                (fmt_enter_dir(Lang::En, "dir1"), "dir1"),
                (fmt_delete(Lang::En, "item.txt"), "item.txt"),
                (fmt_zoom_factor(Lang::En, 4.0), "4.0"),
            ];
            for (out, param) in en_cases {
                assert!(out.is_ascii(), "fmt EN output not ASCII: {out}");
                assert!(
                    out.contains(param),
                    "fmt EN output {out:?} missing {param:?}"
                );
            }
        }
        assert_eq!(fmt_current_color(Lang::Zh, "红"), "当前颜色：红");
        assert_eq!(
            fmt_desktop_audio_status(Lang::Zh, "正在播放"),
            "桌面声音：正在播放"
        );
        assert_eq!(fmt_enter_dir(Lang::Zh, "目录A"), "进入目录 目录A");
        assert_eq!(fmt_delete(Lang::Zh, "文件A"), "删除 文件A");
        assert_eq!(fmt_connect_device(Lang::Zh, "电脑A"), "连接 电脑A");
    }

    #[test]
    fn control_refusal_reason_maps_all_codes_and_falls_back_safely() {
        let codes = ["not_allowed", "held", "shared", "declined", "unavailable"];
        let mut en_seen = Vec::new();
        for code in codes {
            let zh = control_refusal_reason(Lang::Zh, code);
            let en = control_refusal_reason(Lang::En, code);
            assert!(!zh.trim().is_empty(), "empty ZH refusal for {code}");
            assert!(!en.trim().is_empty(), "empty EN refusal for {code}");
            assert!(en.is_ascii(), "EN refusal not ASCII for {code}: {en}");
            en_seen.push(en);
        }
        en_seen.sort_unstable();
        en_seen.dedup();
        assert_eq!(
            en_seen.len(),
            codes.len(),
            "distinct codes map to distinct EN tips"
        );

        for unknown in ["", "bogus_reason", "HELD", "  ", "relay_not_allowed", "???"] {
            for lang in [Lang::Zh, Lang::En] {
                let msg = control_refusal_reason(lang, unknown);
                assert!(!msg.is_empty(), "empty fallback for {unknown:?}");
            }
            let en_fallback = control_refusal_reason(Lang::En, unknown);
            assert!(en_fallback.is_ascii(), "fallback not ASCII: {en_fallback}");
            assert_eq!(
                en_fallback,
                control_refusal_reason(Lang::En, "another_unknown_code")
            );
        }
    }

    #[test]
    fn a11y_labels_avoid_widget_type_words() {
        for label in field_arrays!(
            A11Y_ZH,
            A11Y_EN,
            A11yText {
                panel_title,
                zoom_in,
                zoom_out,
                reset_zoom,
                remote_left_click,
                remote_right_click,
                remote_left_double_click,
                show_keyboard,
                hide_keyboard,
                press_esc,
                press_tab,
                control_required_hint,
                view_only_local_zoom_hint,
                show_password,
                hide_password,
                open_menu,
                expand_details,
                collapse_details,
                close_notification,
                mic_uplink_active,
                mic_enabling,
                muted_unmute_hint,
                return_full_picture,
                current_zoom,
                pan_left,
                pan_right,
                pan_up,
                pan_down,
                picture_label,
            }
        )
        .0
        {
            assert!(
                !label.contains("按钮"),
                "ZH a11y label contains 按钮: {label}"
            );
        }
        for label in field_arrays!(
            A11Y_ZH,
            A11Y_EN,
            A11yText {
                panel_title,
                zoom_in,
                zoom_out,
                reset_zoom,
                remote_left_click,
                remote_right_click,
                remote_left_double_click,
                show_keyboard,
                hide_keyboard,
                press_esc,
                press_tab,
                control_required_hint,
                view_only_local_zoom_hint,
                show_password,
                hide_password,
                open_menu,
                expand_details,
                collapse_details,
                close_notification,
                mic_uplink_active,
                mic_enabling,
                muted_unmute_hint,
                return_full_picture,
                current_zoom,
                pan_left,
                pan_right,
                pan_up,
                pan_down,
                picture_label,
            }
        )
        .1
        {
            assert!(
                !label.to_ascii_lowercase().contains("button"),
                "EN a11y label contains button: {label}"
            );
        }
    }
}

pub fn fmt_transferring_badge(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("传输中 {}", p0),
        Lang::En => format!("Transferring {}", p0),
    }
}

pub fn fmt_reset_zoom_ratio(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("{:.1}× 还原", p0),
        Lang::En => format!("{:.1}x reset", p0),
    }
}

pub fn fmt_downloading_pct(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("正在下载 {}%", p0),
        Lang::En => format!("Downloading {}%", p0),
    }
}

pub fn fmt_clipboard_files_summary(
    lang: Lang,
    p0: impl std::fmt::Display,
    p1: impl std::fmt::Display,
) -> String {
    match lang {
        Lang::Zh => format!("被控端剪贴板含 {} 项文件（约 {:.1} MB）", p0, p1),
        Lang::En => format!("Host clipboard has {} files (about {:.1} MB)", p0, p1),
    }
}

pub fn fmt_mic_status_line(
    lang: Lang,
    p0: impl std::fmt::Display,
    p1: impl std::fmt::Display,
    p2: impl std::fmt::Display,
) -> String {
    match lang {
        Lang::Zh => format!("麦克风：{}{}{}", p0, p1, p2),
        Lang::En => format!("Microphone: {}{}{}", p0, p1, p2),
    }
}

pub fn fmt_mic_status_error(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("麦克风状态：{}", p0),
        Lang::En => format!("Microphone status: {}", p0),
    }
}
