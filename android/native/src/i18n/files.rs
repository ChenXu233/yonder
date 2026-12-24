//! Bilingual strings for file transfer, files-page IA, SAF pickers and notifications.
//!
//! Pure `std` resource table: callers match on enums, integer wire codes or ASCII
//! reason/error codes and render with these strings. Never branch business logic
//! on translated text.

use super::Lang;

/// Maximum files accepted from one SAF picker batch (mirrors W-14 single-batch cap).
pub const SAF_MAX_SELECTION_FILES: usize = 200;

/// Numeric failure codes of `features::file_transfer::wire::code` (kept local so
/// this module stays pure `std`).
pub mod wire_code {
    pub const OK: i32 = 0;
    pub const PROTOCOL: i32 = 1;
    pub const DENIED: i32 = 2;
    pub const NOT_FOUND: i32 = 3;
    pub const EXISTS: i32 = 4;
    pub const NO_SPACE: i32 = 5;
    pub const IO: i32 = 6;
    pub const BUSY: i32 = 7;
    pub const CHANGED: i32 = 8;
    pub const CANCELLED: i32 = 9;
}

/// Pure-`std` mirror of transfer task states for label rendering. Callers convert
/// `TaskState` (and direction) into this enum instead of comparing label strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Queued,
    Running,
    Uploading,
    Downloading,
    Paused,
    Done,
    Skipped,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug)]
pub struct FilesText {
    // Preserved verbatim in name, type and meaning from files_page.rs::FilesText.
    pub delete_selected: &'static str,
    pub delete_title: fn(usize) -> String,
    pub delete_consequence: &'static str,
    pub delete_more: fn(usize) -> String,
    pub delete_confirm: &'static str,

    // files_page.rs headings, banners, buttons and hints.
    pub page_title: &'static str,
    pub banner_files_unsupported: &'static str,
    pub banner_files_forbidden: &'static str,
    pub reading_note: &'static str,
    pub remote_computer: &'static str,
    pub up: &'static str,
    pub refresh: &'static str,
    pub remote_roots_label: &'static str,
    pub loading_remote_dir: &'static str,
    pub dir_empty_note: &'static str,
    pub new_folder: &'static str,
    pub rename_selected: &'static str,
    pub download_selected_to_local: &'static str,
    pub new_folder_name_hint: &'static str,
    pub new_name: &'static str,
    pub rename_name_label: &'static str,
    pub ok: &'static str,
    pub rename_hint: &'static str,
    pub mkdir_needs_subdir: &'static str,
    pub local_section: &'static str,
    pub upload_selected_to_remote: &'static str,
    pub export_to_downloads_action: &'static str,
    pub export_files_only: &'static str,
    pub enable_all_files_settings: &'static str,
    pub browse_public_storage_checkbox: &'static str,
    pub enter_remote_subdir_first: &'static str,
    pub transfer_tasks_header: &'static str,
    pub clear_finished: &'static str,
    pub no_transfer_tasks: &'static str,
    pub folder_label: &'static str,
    pub open: &'static str,
    pub enter: &'static str,
    pub upload_arrow: &'static str,
    pub download_arrow: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub cancel: &'static str,
    pub remove: &'static str,
    pub upload: &'static str,
    pub download: &'static str,
    pub rename: &'static str,
    pub delete: &'static str,

    // Task state labels (state_label in file_transfer.rs + shared running label).
    pub state_queued: &'static str,
    pub state_running: &'static str,
    pub state_uploading: &'static str,
    pub state_downloading: &'static str,
    pub state_paused: &'static str,
    pub state_done: &'static str,
    pub state_skipped: &'static str,
    pub state_failed: &'static str,
    pub state_cancelled: &'static str,

    // FileManager notice strings.
    pub notice_duplicate_task: &'static str,
    pub notice_upload_needs_subdir: &'static str,
    pub notice_local_outside_scope: &'static str,
    pub notice_upload_queued: &'static str,
    pub notice_download_outside_scope: &'static str,
    pub default_download_item: &'static str,
    pub notice_nothing_to_download: &'static str,
    pub notice_invalid_folder_name: &'static str,
    pub notice_mkdir_working: &'static str,
    pub notice_mkdir_done: &'static str,
    pub notice_delete_select_valid: &'static str,
    pub notice_deleting: &'static str,
    pub notice_invalid_new_name: &'static str,
    pub notice_cannot_rename_root: &'static str,
    pub notice_renaming: &'static str,
    pub notice_renamed: &'static str,
    pub notice_select_export_file: &'static str,
    pub notice_exporting: &'static str,
    pub notice_export_thread_failed: &'static str,
    pub notice_read_local_dir_failed: &'static str,
    pub notice_open_local_dir_failed: &'static str,
    pub notice_mkdir_failed: &'static str,
    pub notice_partial_delete_failed: &'static str,
    pub notice_rename_failed: &'static str,

    // Error reason phrases and reason prefixes (use fmt_error_with_detail when a
    // detail string follows a reason prefix).
    pub status_ok: &'static str,
    pub err_dir_not_found: &'static str,
    pub err_not_found: &'static str,
    pub err_permission_denied: &'static str,
    pub err_remote_forbidden: &'static str,
    pub err_remote_not_writable: &'static str,
    pub err_no_space: &'static str,
    pub err_connection_lost: &'static str,
    pub err_too_many_requests: &'static str,
    pub err_invalid_name: &'static str,
    pub err_not_directory: &'static str,
    pub err_operation_cancelled: &'static str,
    pub err_exists: &'static str,
    pub err_protocol: &'static str,
    pub err_busy: &'static str,
    pub err_io_failed: &'static str,
    pub err_changed: &'static str,
    pub err_unknown: &'static str,
    pub err_timeout: &'static str,
    pub err_unsupported: &'static str,
    pub err_local_root_unset: &'static str,
    pub err_local_root_unavailable: &'static str,
    pub err_resolve_dir: &'static str,
    pub err_outside_browse_scope: &'static str,
    pub err_link_not_allowed: &'static str,
    pub err_not_absolute: &'static str,
    pub err_path_not_dir: &'static str,
    pub err_path_empty_or_too_long: &'static str,
    pub err_invalid_path_name: &'static str,
    pub err_windows_invalid_name: &'static str,
    pub err_too_many_entries: &'static str,
    pub err_no_parent_dir: &'static str,
    pub err_recursive_delete_required: &'static str,
    pub err_target_root_not_dir: &'static str,
    pub err_target_parent_not_dir: &'static str,
    pub err_partial_replaced: &'static str,
    pub err_cannot_upload_root: &'static str,
    pub err_no_file_parent: &'static str,
    pub err_path_invalid_chars: &'static str,
    pub err_folder_too_many_items: &'static str,
    pub err_file_count_limit: &'static str,
    pub err_dir_no_content: &'static str,
    pub err_source_outside_root: &'static str,
    pub err_source_changed: &'static str,
    pub err_remote_folder_invalid: &'static str,
    pub err_no_unique_folder: &'static str,
    pub err_folder_outside_download: &'static str,
    pub err_invalid_task_key: &'static str,
    pub err_target_not_dir: &'static str,
    pub err_resume_offset_invalid_local: &'static str,
    pub err_size_mismatch: &'static str,
    pub err_target_is_dir: &'static str,
    pub err_save_failed: &'static str,
    pub err_item_failed: &'static str,
    pub err_remote_too_many_items: &'static str,
    pub err_remote_bad_name: &'static str,
    pub err_remote_root_no_path: &'static str,
    pub err_remote_name_separator: &'static str,
    pub err_no_remote_listing: &'static str,
    pub err_mkdir_bad_response: &'static str,
    pub err_rename_bad_response: &'static str,
    pub err_delete_bad_response: &'static str,
    pub err_no_exists_result: &'static str,
    pub err_remote_cleanup_timeout: &'static str,
    pub err_remote_cleanup_refused: &'static str,
    pub err_local_source_invalid: &'static str,
    pub err_nothing_to_upload: &'static str,
    pub err_remote_name_writing: &'static str,
    pub err_remote_source_invalid: &'static str,
    pub err_download_dir_invalid: &'static str,
    pub err_no_upload_plan: &'static str,
    pub err_upload_plan_mismatch: &'static str,
    pub err_upload_start_refused: &'static str,
    pub err_unexpected_upload_data: &'static str,
    pub err_unknown_item_acked: &'static str,
    pub err_duplicate_item_acked: &'static str,
    pub err_read_source_failed: &'static str,
    pub err_wait_ack_failed: &'static str,
    pub err_no_download_manifest: &'static str,
    pub err_manifest_mismatch: &'static str,
    pub err_remote_source_changed: &'static str,
    pub err_download_start_refused: &'static str,
    pub err_remote_resume_invalid: &'static str,
    pub err_receive_interrupted: &'static str,
    pub err_unexpected_download_ack: &'static str,
    pub err_out_of_order_item: &'static str,
    pub err_data_for_dir: &'static str,
    pub err_noncontiguous_data: &'static str,
    pub err_chunk_too_large: &'static str,
    pub err_write_local_failed: &'static str,
    pub err_cleanup_temp_failed: &'static str,

    // file_saf.rs export error strings.
    pub export_err_file_missing: &'static str,
    pub export_err_no_name: &'static str,
    pub export_err_env_not_ready: &'static str,
    pub export_err_android_only: &'static str,
    pub export_err_no_resolver: &'static str,
    pub export_err_no_downloads_dir: &'static str,
    pub export_err_create_denied: &'static str,
    pub export_err_no_output_stream: &'static str,
    pub export_err_version: &'static str,
    pub export_err_mkdir: &'static str,
    pub export_err_copy: &'static str,
    pub export_err_build_uri: &'static str,
    pub export_err_parse_uri: &'static str,
    pub export_err_create_meta: &'static str,
    pub export_err_write_meta: &'static str,
    pub export_err_fill_meta: &'static str,
    pub export_err_open_local: &'static str,
    pub export_err_read_local: &'static str,
    pub export_err_buffer_alloc: &'static str,
    pub export_err_write_downloads: &'static str,
    pub export_err_flush: &'static str,
    pub export_err_close: &'static str,
    pub export_err_failed: &'static str,

    // W-14 files IA.
    pub remote_tab: &'static str,
    pub local_tab: &'static str,
    pub tasks_tab: &'static str,
    pub transfer_tab: &'static str,
    pub target_path: &'static str,
    pub upload_selected: &'static str,
    pub download_selected: &'static str,
    pub pick_files_upload: &'static str,
    pub pick_photos_upload: &'static str,
    pub all_files_permission_advanced: &'static str,
    pub advanced_storage_access: &'static str,
    pub task_list: &'static str,
    pub col_name: &'static str,
    pub col_size: &'static str,
    pub col_actions: &'static str,
    pub browse_tap_hint: &'static str,
    pub no_files: &'static str,
    pub dir_empty: &'static str,
    pub tasks_empty: &'static str,
    pub view_only_files_reason: &'static str,
    pub dir_upload_unsupported_reason: &'static str,
    pub back_to_session: &'static str,

    // Cancel confirmation and file context menu.
    pub cancel_confirm_title: &'static str,
    pub cancel_continue: &'static str,
    pub cancel_keep: &'static str,
    pub cancel_confirm_action: &'static str,
    pub menu_download: &'static str,
    pub menu_upload_here: &'static str,
    pub menu_rename: &'static str,
    pub menu_delete: &'static str,
    pub menu_cancel: &'static str,

    // SAF picker, staging/discard, completion/failure notices and storage access.
    pub saf_picker_launch_failed: &'static str,
    pub saf_picker_unsupported: &'static str,
    pub saf_preparing: &'static str,
    pub saf_selection_cancelled: &'static str,
    pub saf_selection_interrupted: &'static str,
    pub err_saf_insufficient_space: &'static str,
    pub err_uri_unreadable: &'static str,
    pub err_too_large: &'static str,
    pub err_invalid_uri: &'static str,
    pub saf_target_changed_discarded: &'static str,
    pub saf_upload_needs_permission: &'static str,
    pub notify_transfer_done_title: &'static str,
    pub notify_transfer_failed_title: &'static str,
    pub notify_transfer_cancelled_title: &'static str,
    pub storage_settings_opened: &'static str,
    pub storage_all_files_enabled: &'static str,
    pub storage_settings_open_failed: &'static str,
    pub storage_permission_granted: &'static str,
    pub invalid_or_unwritable_name: &'static str,
    pub dir_not_absolute: &'static str,
    pub same_name_exists: &'static str,
    pub scan_cancelled_label: &'static str,
    pub select_specific_file_upload: &'static str,
    pub staging_dir_missing: &'static str,
    pub staging_dir_outside_scope: &'static str,
}

pub const ZH_CN: FilesText = FilesText {
    delete_selected: "删除选中",
    delete_title: |n| format!("删除 {n} 个项目？"),
    delete_consequence: "删除后无法恢复",
    delete_more: |rest| format!("… 以及另外 {rest} 项"),
    delete_confirm: "确认删除",

    page_title: "文件传输",
    banner_files_unsupported: "被控端未协商 files 文件传输能力",
    banner_files_forbidden: "没有 files 权限 / 被控端未授权文件访问",
    reading_note: "读取中…",
    remote_computer: "远端电脑",
    up: "上级",
    refresh: "刷新",
    remote_roots_label: "根目录（磁盘与常用位置）",
    loading_remote_dir: "正在读取远端目录…",
    dir_empty_note: "（目录为空）",
    new_folder: "新建文件夹",
    rename_selected: "重命名选中",
    download_selected_to_local: "下载选中到本机",
    new_folder_name_hint: "新文件夹名称",
    new_name: "新建名称",
    rename_name_label: "重命名名称",
    ok: "确定",
    rename_hint: "新名称",
    mkdir_needs_subdir: "请先进入远端具体目录再新建文件夹",
    local_section: "本机",
    upload_selected_to_remote: "上传选中到远端",
    export_to_downloads_action: "导出到系统下载目录",
    export_files_only: "导出仅支持文件，请选择本地文件",
    enable_all_files_settings: "开启完整存储访问（设置）",
    browse_public_storage_checkbox: "直接浏览公共存储（需已授权）",
    enter_remote_subdir_first: "请先进入远端具体目录",
    transfer_tasks_header: "传输任务",
    clear_finished: "清除已完成",
    no_transfer_tasks: "暂无传输任务",
    folder_label: "文件夹",
    open: "打开",
    enter: "进入",
    upload_arrow: "↑ 上传",
    download_arrow: "↓ 下载",
    pause: "暂停",
    resume: "继续",
    cancel: "取消",
    remove: "移除",
    upload: "上传",
    download: "下载",
    rename: "重命名",
    delete: "删除",

    state_queued: "排队中",
    state_running: "传输中",
    state_uploading: "正在上传",
    state_downloading: "正在下载",
    state_paused: "已暂停",
    state_done: "已完成",
    state_skipped: "已跳过",
    state_failed: "失败",
    state_cancelled: "已取消",

    notice_duplicate_task: "相同任务已在传输列表中",
    notice_upload_needs_subdir: "请先进入远端具体目录再上传",
    notice_local_outside_scope: "本地文件不在允许访问的目录内",
    notice_upload_queued: "已加入上传队列",
    notice_download_outside_scope: "本地下载目录不在允许访问的范围内",
    default_download_item: "下载项",
    notice_nothing_to_download: "没有可下载的项目（已跳过链接项）",
    notice_invalid_folder_name: "文件夹名称不合法",
    notice_mkdir_working: "正在新建文件夹…",
    notice_mkdir_done: "已新建文件夹",
    notice_delete_select_valid: "请选择要删除的远端文件或文件夹（根目录不可删除）",
    notice_deleting: "正在删除…",
    notice_invalid_new_name: "新名称不合法",
    notice_cannot_rename_root: "根目录不能重命名",
    notice_renaming: "正在重命名…",
    notice_renamed: "已重命名",
    notice_select_export_file: "请选择要导出的本地文件",
    notice_exporting: "正在导出到系统下载目录…",
    notice_export_thread_failed: "无法启动导出任务线程",
    notice_read_local_dir_failed: "读取本地目录失败",
    notice_open_local_dir_failed: "无法打开本地目录",
    notice_mkdir_failed: "新建文件夹失败",
    notice_partial_delete_failed: "部分删除失败",
    notice_rename_failed: "重命名失败",

    status_ok: "成功",
    err_dir_not_found: "目录不存在",
    err_not_found: "文件或目录不存在",
    err_permission_denied: "无权限",
    err_remote_forbidden: "远端未授权文件访问",
    err_remote_not_writable: "远端路径不可写",
    err_no_space: "磁盘空间不足",
    err_connection_lost: "连接已断开",
    err_too_many_requests: "请求过于频繁，请稍后重试",
    err_invalid_name: "名称不合法",
    err_not_directory: "目标不是目录",
    err_operation_cancelled: "操作已取消",
    err_exists: "同名文件或文件夹已存在",
    err_protocol: "文件协议错误",
    err_busy: "被控端忙，请稍后重试",
    err_io_failed: "文件读写失败",
    err_changed: "文件已变化或无法续传",
    err_unknown: "文件操作失败",
    err_timeout: "操作超时，请重试",
    err_unsupported: "不支持该操作",
    err_local_root_unset: "本地根目录未设置",
    err_local_root_unavailable: "本地根目录不可用",
    err_resolve_dir: "无法解析目标目录",
    err_outside_browse_scope: "路径超出允许浏览的目录范围",
    err_link_not_allowed: "不允许通过链接或重解析点访问",
    err_not_absolute: "路径必须是绝对路径",
    err_path_not_dir: "路径不是目录",
    err_path_empty_or_too_long: "路径为空或过长",
    err_invalid_path_name: "路径包含非法名称",
    err_windows_invalid_name: "路径名称在 Windows 上不可用",
    err_too_many_entries: "目录项目过多",
    err_no_parent_dir: "无法获取上级目录",
    err_recursive_delete_required: "目录需要递归删除",
    err_target_root_not_dir: "目标根目录不是目录",
    err_target_parent_not_dir: "目标上级目录不是普通目录",
    err_partial_replaced: "断点临时文件已被替换",
    err_cannot_upload_root: "无法上传存储或磁盘根目录",
    err_no_file_parent: "无法获取文件所在目录",
    err_path_invalid_chars: "路径包含无效字符",
    err_folder_too_many_items: "目录包含过多项目",
    err_file_count_limit: "文件数量超过上限",
    err_dir_no_content: "目录没有文件内容",
    err_source_outside_root: "源文件路径超出根目录",
    err_source_changed: "源文件在传输过程中已修改",
    err_remote_folder_invalid: "远端顶层文件夹名称非法",
    err_no_unique_folder: "无法创建可用的目标文件夹",
    err_folder_outside_download: "目标文件夹超出下载目录",
    err_invalid_task_key: "任务标识无效",
    err_target_not_dir: "目标路径不是目录",
    err_resume_offset_invalid_local: "断点位置超出已接收数据",
    err_size_mismatch: "接收数据大小与清单不一致",
    err_target_is_dir: "目标位置已存在同名目录",
    err_save_failed: "保存目标文件失败",
    err_item_failed: "项目传输失败",
    err_remote_too_many_items: "远端目录项目过多",
    err_remote_bad_name: "远端返回了非法的文件名",
    err_remote_root_no_path: "远端根目录项缺少路径",
    err_remote_name_separator: "远端文件名包含路径分隔符",
    err_no_remote_listing: "被控端未返回目录列表",
    err_mkdir_bad_response: "新建文件夹操作返回了意外的响应",
    err_rename_bad_response: "重命名操作返回了意外的响应",
    err_delete_bad_response: "删除操作返回了意外的响应",
    err_no_exists_result: "被控端未返回重名检查结果",
    err_remote_cleanup_timeout: "清理被控端临时文件超时",
    err_remote_cleanup_refused: "被控端拒绝清理临时文件",
    err_local_source_invalid: "本地源路径无效",
    err_nothing_to_upload: "没有可上传的文件",
    err_remote_name_writing: "远端同名文件正在被其他任务写入",
    err_remote_source_invalid: "远端源路径无效",
    err_download_dir_invalid: "下载目录无效",
    err_no_upload_plan: "被控端未返回上传计划",
    err_upload_plan_mismatch: "上传计划与任务不匹配",
    err_upload_start_refused: "被控端拒绝开始上传",
    err_unexpected_upload_data: "上传过程中收到了意外数据",
    err_unknown_item_acked: "被控端确认了未知项目",
    err_duplicate_item_acked: "被控端重复确认同一项目",
    err_read_source_failed: "读取源文件失败",
    err_wait_ack_failed: "等待被控端确认保存失败",
    err_no_download_manifest: "被控端未返回下载清单",
    err_manifest_mismatch: "下载清单与任务不匹配",
    err_remote_source_changed: "远端源文件已修改",
    err_download_start_refused: "被控端拒绝开始下载",
    err_remote_resume_invalid: "被控端返回的续传位置无效",
    err_receive_interrupted: "接收文件数据中断",
    err_unexpected_download_ack: "下载收到意外的确认消息",
    err_out_of_order_item: "被控端发送了乱序的文件项",
    err_data_for_dir: "被控端向目录项发送了文件数据",
    err_noncontiguous_data: "被控端发送的数据不连续",
    err_chunk_too_large: "数据块超出文件大小",
    err_write_local_failed: "写入本地文件失败",
    err_cleanup_temp_failed: "清理临时文件失败",

    export_err_file_missing: "要导出的本地文件不存在",
    export_err_no_name: "无法获取文件名",
    export_err_env_not_ready: "Android 运行环境尚未就绪，无法导出",
    export_err_android_only: "导出到系统下载目录仅支持 Android 设备",
    export_err_no_resolver: "无法获取系统内容解析器",
    export_err_no_downloads_dir: "无法定位系统下载目录",
    export_err_create_denied: "在系统下载目录中创建文件被拒绝",
    export_err_no_output_stream: "无法打开下载文件的输出流",
    export_err_version: "读取系统版本失败",
    export_err_mkdir: "无法创建 Download/Yonder 目录",
    export_err_copy: "复制到系统下载目录失败",
    export_err_build_uri: "构造下载目录地址失败",
    export_err_parse_uri: "解析下载目录地址失败",
    export_err_create_meta: "创建文件信息失败",
    export_err_write_meta: "写入文件信息失败",
    export_err_fill_meta: "填写文件信息失败",
    export_err_open_local: "打开本地文件失败",
    export_err_read_local: "读取本地文件失败",
    export_err_buffer_alloc: "分配传输缓冲区失败",
    export_err_write_downloads: "写入系统下载目录失败",
    export_err_flush: "刷新下载文件失败",
    export_err_close: "关闭下载文件失败",
    export_err_failed: "导出到下载目录失败",

    remote_tab: "远端",
    local_tab: "本机",
    tasks_tab: "任务",
    transfer_tab: "传输",
    target_path: "目标路径",
    upload_selected: "上传选中项",
    download_selected: "下载选中项",
    pick_files_upload: "从手机选择文件上传",
    pick_photos_upload: "从相册选择照片上传",
    all_files_permission_advanced: "查看全部文件权限（进阶）",
    advanced_storage_access: "高级存储访问",
    task_list: "任务列表",
    col_name: "文件名",
    col_size: "大小",
    col_actions: "操作",
    browse_tap_hint: "点按目录进入；文件名称打开操作菜单",
    no_files: "暂无文件",
    dir_empty: "目录为空",
    tasks_empty: "传输任务为空",
    view_only_files_reason: "仅观看模式未授权文件权限，无法浏览或传输文件",
    dir_upload_unsupported_reason: "当前目录不支持直接上传，请先进入远端具体目录",
    back_to_session: "返回会话",

    cancel_confirm_title: "取消这个传输任务？",
    cancel_continue: "继续传输",
    cancel_keep: "暂不取消",
    cancel_confirm_action: "确认取消任务",
    menu_download: "下载",
    menu_upload_here: "上传到当前目录",
    menu_rename: "重命名",
    menu_delete: "删除",
    menu_cancel: "取消",

    saf_picker_launch_failed: "无法打开系统文件选择器",
    saf_picker_unsupported: "当前安装包不支持系统文件选择器，请使用高级存储访问或升级安装包",
    saf_preparing: "正在准备所选文件…",
    saf_selection_cancelled: "已取消选择",
    saf_selection_interrupted: "选择已中断，请重试",
    err_saf_insufficient_space: "手机可用存储空间不足，需预留安全空间",
    err_uri_unreadable: "无法读取所选文件内容，文件可能已被移动或删除",
    err_too_large: "所选文件过大，超出大小限制",
    err_invalid_uri: "所选文件地址无效",
    saf_target_changed_discarded: "目标设备或目录已变化，已取消本次所选文件上传",
    saf_upload_needs_permission: "本次上传需要会话与文件权限",
    notify_transfer_done_title: "传输完成",
    notify_transfer_failed_title: "传输失败",
    notify_transfer_cancelled_title: "传输已取消",
    storage_settings_opened: "已打开系统存储权限设置，授权后返回应用自动生效",
    storage_all_files_enabled: "已开启全部文件访问权限",
    storage_settings_open_failed: "无法打开系统设置页面",
    storage_permission_granted: "已授予存储权限，可浏览公共目录",
    invalid_or_unwritable_name: "名称无效或当前目录不可写入",
    dir_not_absolute: "目录不是绝对路径",
    same_name_exists: "同名文件已存在",
    scan_cancelled_label: "扫描已取消",
    select_specific_file_upload: "请选择具体文件上传",
    staging_dir_missing: "暂存批次目录不存在或不可读",
    staging_dir_outside_scope: "暂存批次目录不在允许的暂存范围内",
};

pub const EN: FilesText = FilesText {
    delete_selected: "Delete selected",
    delete_title: |n| {
        if n == 1 {
            "Delete 1 item?".to_owned()
        } else {
            format!("Delete {n} items?")
        }
    },
    delete_consequence: "This cannot be undone",
    delete_more: |rest| format!("... and {rest} more"),
    delete_confirm: "Confirm delete",

    page_title: "File Transfer",
    banner_files_unsupported: "The remote host did not negotiate the files capability",
    banner_files_forbidden: "Missing files permission; remote file access is not authorized",
    reading_note: "Loading...",
    remote_computer: "Remote Computer",
    up: "Up",
    refresh: "Refresh",
    remote_roots_label: "Roots (drives and common locations)",
    loading_remote_dir: "Loading remote folder...",
    dir_empty_note: "(Folder is empty)",
    new_folder: "New Folder",
    rename_selected: "Rename Selected",
    download_selected_to_local: "Download Selected to This Device",
    new_folder_name_hint: "New folder name",
    new_name: "New name",
    rename_name_label: "New name",
    ok: "OK",
    rename_hint: "New name",
    mkdir_needs_subdir: "Open a specific remote folder before creating a new folder",
    local_section: "Local",
    upload_selected_to_remote: "Upload Selected to Remote",
    export_to_downloads_action: "Export to System Downloads",
    export_files_only: "Export only supports files; please select local files",
    enable_all_files_settings: "Enable All Files Access (Settings)",
    browse_public_storage_checkbox: "Browse public storage directly (requires permission)",
    enter_remote_subdir_first: "Open a specific remote folder first",
    transfer_tasks_header: "Transfer Tasks",
    clear_finished: "Clear Completed",
    no_transfer_tasks: "No transfer tasks yet",
    folder_label: "Folder",
    open: "Open",
    enter: "Enter",
    upload_arrow: "Upload",
    download_arrow: "Download",
    pause: "Pause",
    resume: "Resume",
    cancel: "Cancel",
    remove: "Remove",
    upload: "Upload",
    download: "Download",
    rename: "Rename",
    delete: "Delete",

    state_queued: "Queued",
    state_running: "Transferring",
    state_uploading: "Uploading",
    state_downloading: "Downloading",
    state_paused: "Paused",
    state_done: "Completed",
    state_skipped: "Skipped",
    state_failed: "Failed",
    state_cancelled: "Cancelled",

    notice_duplicate_task: "The same task is already in the transfer list",
    notice_upload_needs_subdir: "Open a specific remote folder before uploading",
    notice_local_outside_scope: "Local file is outside the allowed folders",
    notice_upload_queued: "Added to the upload queue",
    notice_download_outside_scope: "Local download folder is outside the allowed scope",
    default_download_item: "Download item",
    notice_nothing_to_download: "Nothing to download (links were skipped)",
    notice_invalid_folder_name: "Invalid folder name",
    notice_mkdir_working: "Creating folder...",
    notice_mkdir_done: "Folder created",
    notice_delete_select_valid: "Select remote files or folders to delete (root folders cannot be deleted)",
    notice_deleting: "Deleting...",
    notice_invalid_new_name: "Invalid new name",
    notice_cannot_rename_root: "Root folders cannot be renamed",
    notice_renaming: "Renaming...",
    notice_renamed: "Renamed",
    notice_select_export_file: "Select a local file to export",
    notice_exporting: "Exporting to system Downloads...",
    notice_export_thread_failed: "Could not start the export worker thread",
    notice_read_local_dir_failed: "Failed to read the local folder",
    notice_open_local_dir_failed: "Cannot open the local folder",
    notice_mkdir_failed: "Failed to create folder",
    notice_partial_delete_failed: "Some items could not be deleted",
    notice_rename_failed: "Rename failed",

    status_ok: "Succeeded",
    err_dir_not_found: "Directory does not exist",
    err_not_found: "File or folder does not exist",
    err_permission_denied: "Permission denied",
    err_remote_forbidden: "Remote file access is not authorized",
    err_remote_not_writable: "Remote path is not writable",
    err_no_space: "Not enough disk space",
    err_connection_lost: "Connection lost",
    err_too_many_requests: "Too many requests; please try again later",
    err_invalid_name: "Invalid name",
    err_not_directory: "Not a directory",
    err_operation_cancelled: "Operation cancelled",
    err_exists: "A file or folder with that name already exists",
    err_protocol: "File protocol error",
    err_busy: "The remote host is busy; please try again later",
    err_io_failed: "File read or write failed",
    err_changed: "File changed or cannot be resumed",
    err_unknown: "File operation failed",
    err_timeout: "Operation timed out; please try again",
    err_unsupported: "Operation not supported",
    err_local_root_unset: "Local root folder is not set",
    err_local_root_unavailable: "Local root folder is unavailable",
    err_resolve_dir: "Cannot resolve target directory",
    err_outside_browse_scope: "Path is outside the allowed browse scope",
    err_link_not_allowed: "Access through links or reparse points is not allowed",
    err_not_absolute: "Path must be absolute",
    err_path_not_dir: "Path is not a directory",
    err_path_empty_or_too_long: "Path is empty or too long",
    err_invalid_path_name: "Path contains an invalid name",
    err_windows_invalid_name: "Name is not valid on Windows",
    err_too_many_entries: "Too many items in folder",
    err_no_parent_dir: "Cannot get the parent folder",
    err_recursive_delete_required: "Deleting a folder requires recursive deletion",
    err_target_root_not_dir: "Target root is not a directory",
    err_target_parent_not_dir: "Target parent is not a regular folder",
    err_partial_replaced: "Partial transfer temp file was replaced",
    err_cannot_upload_root: "Cannot upload a storage or drive root",
    err_no_file_parent: "Cannot get the containing folder",
    err_path_invalid_chars: "Path contains invalid characters",
    err_folder_too_many_items: "Folder contains too many items",
    err_file_count_limit: "File count exceeds the limit",
    err_dir_no_content: "A folder has no file content",
    err_source_outside_root: "Source path is outside the source root",
    err_source_changed: "Source file changed during transfer",
    err_remote_folder_invalid: "Remote top-level folder name is invalid",
    err_no_unique_folder: "Cannot find an available target folder name",
    err_folder_outside_download: "Target folder is outside the download folder",
    err_invalid_task_key: "Invalid task ID",
    err_target_not_dir: "Target path is not a directory",
    err_resume_offset_invalid_local: "Resume offset exceeds received data",
    err_size_mismatch: "Received data size does not match the manifest",
    err_target_is_dir: "A folder with the same name already exists at the target",
    err_save_failed: "Failed to save the target file",
    err_item_failed: "Item transfer failed",
    err_remote_too_many_items: "Remote folder has too many items",
    err_remote_bad_name: "Remote host returned an invalid file name",
    err_remote_root_no_path: "Remote root entry is missing its path",
    err_remote_name_separator: "Remote file name contains a path separator",
    err_no_remote_listing: "Remote host did not return a folder listing",
    err_mkdir_bad_response: "Unexpected response to create-folder request",
    err_rename_bad_response: "Unexpected response to rename request",
    err_delete_bad_response: "Unexpected response to delete request",
    err_no_exists_result: "Remote host did not return name-conflict check results",
    err_remote_cleanup_timeout: "Timed out cleaning up remote temporary files",
    err_remote_cleanup_refused: "Remote host refused to clean up temporary files",
    err_local_source_invalid: "Local source path is invalid",
    err_nothing_to_upload: "There are no files to upload",
    err_remote_name_writing: "A remote file with the same name is being written by another task",
    err_remote_source_invalid: "Remote source path is invalid",
    err_download_dir_invalid: "Download folder is invalid",
    err_no_upload_plan: "Remote host did not return an upload plan",
    err_upload_plan_mismatch: "Upload plan does not match the task",
    err_upload_start_refused: "Remote host refused to start upload",
    err_unexpected_upload_data: "Unexpected data received during upload",
    err_unknown_item_acked: "Remote host confirmed an unknown item",
    err_duplicate_item_acked: "Remote host confirmed the same item twice",
    err_read_source_failed: "Failed to read the source file",
    err_wait_ack_failed: "Failed waiting for remote save confirmation",
    err_no_download_manifest: "Remote host did not return a download manifest",
    err_manifest_mismatch: "Download manifest does not match the task",
    err_remote_source_changed: "Remote source file has changed",
    err_download_start_refused: "Remote host refused to start download",
    err_remote_resume_invalid: "Remote host returned invalid resume offsets",
    err_receive_interrupted: "File data reception was interrupted",
    err_unexpected_download_ack: "Unexpected acknowledgement received during download",
    err_out_of_order_item: "Remote host sent file items out of order",
    err_data_for_dir: "Remote host sent file data for a folder entry",
    err_noncontiguous_data: "Remote host sent non-contiguous data",
    err_chunk_too_large: "Data chunk exceeds file size",
    err_write_local_failed: "Failed to write the local file",
    err_cleanup_temp_failed: "Failed to clean up temporary files",

    export_err_file_missing: "The local file to export does not exist",
    export_err_no_name: "Cannot determine the file name",
    export_err_env_not_ready: "The Android runtime is not ready; cannot export",
    export_err_android_only: "Exporting to system Downloads is only supported on Android",
    export_err_no_resolver: "Cannot access the system content resolver",
    export_err_no_downloads_dir: "Cannot locate the system Downloads folder",
    export_err_create_denied: "Permission denied to create the file in system Downloads",
    export_err_no_output_stream: "Cannot open an output stream for the download file",
    export_err_version: "Failed to read the system version",
    export_err_mkdir: "Cannot create the Download/Yonder folder",
    export_err_copy: "Failed to copy to system Downloads",
    export_err_build_uri: "Failed to build the Downloads address",
    export_err_parse_uri: "Failed to parse the Downloads address",
    export_err_create_meta: "Failed to create file metadata",
    export_err_write_meta: "Failed to write file metadata",
    export_err_fill_meta: "Failed to populate file metadata",
    export_err_open_local: "Failed to open the local file",
    export_err_read_local: "Failed to read the local file",
    export_err_buffer_alloc: "Failed to allocate transfer buffer",
    export_err_write_downloads: "Failed to write to system Downloads",
    export_err_flush: "Failed to flush the downloaded file",
    export_err_close: "Failed to close the downloaded file",
    export_err_failed: "Failed to export to Downloads",

    remote_tab: "Remote",
    local_tab: "Local",
    tasks_tab: "Tasks",
    transfer_tab: "Transfer",
    target_path: "Target path",
    upload_selected: "Upload selected",
    download_selected: "Download selected",
    pick_files_upload: "Choose files from phone to upload",
    pick_photos_upload: "Choose photos from gallery to upload",
    all_files_permission_advanced: "View all files permission (advanced)",
    advanced_storage_access: "Advanced storage access",
    task_list: "Task list",
    col_name: "Name",
    col_size: "Size",
    col_actions: "Actions",
    browse_tap_hint: "Tap a folder to enter it; tap a file name to open the action menu",
    no_files: "No files",
    dir_empty: "Folder is empty",
    tasks_empty: "No transfer tasks",
    view_only_files_reason: "File permission is not granted in view-only mode, so files cannot be browsed or transferred",
    dir_upload_unsupported_reason: "Direct upload is not supported in the current folder; open a specific remote folder first",
    back_to_session: "Back to session",

    cancel_confirm_title: "Cancel this transfer task?",
    cancel_continue: "Continue transfer",
    cancel_keep: "Not now",
    cancel_confirm_action: "Confirm cancel task",
    menu_download: "Download",
    menu_upload_here: "Upload to current folder",
    menu_rename: "Rename",
    menu_delete: "Delete",
    menu_cancel: "Cancel",

    saf_picker_launch_failed: "Cannot open the system file picker",
    saf_picker_unsupported: "This app package does not support the system file picker; use advanced storage access or update the package",
    saf_preparing: "Preparing selected files...",
    saf_selection_cancelled: "Selection cancelled",
    saf_selection_interrupted: "Selection was interrupted; please try again",
    err_saf_insufficient_space: "Not enough free storage on this phone; safety headroom is required",
    err_uri_unreadable: "Cannot read the selected file content; it may have been moved or deleted",
    err_too_large: "The selected file is too large for a single upload",
    err_invalid_uri: "The selected file URI is invalid",
    saf_target_changed_discarded: "Target device or folder changed; upload of the selected files was cancelled",
    saf_upload_needs_permission: "This upload requires a session and file permission",
    notify_transfer_done_title: "Transfer complete",
    notify_transfer_failed_title: "Transfer failed",
    notify_transfer_cancelled_title: "Transfer cancelled",
    storage_settings_opened: "Opened system storage settings; permission takes effect when you return to the app",
    storage_all_files_enabled: "All files access permission is enabled",
    storage_settings_open_failed: "Cannot open the system settings page",
    storage_permission_granted: "Storage permission granted; you can now browse public folders",
    invalid_or_unwritable_name: "Invalid name or directory is not writable",
    dir_not_absolute: "Directory is not an absolute path",
    same_name_exists: "A file with the same name already exists",
    scan_cancelled_label: "Scan cancelled",
    select_specific_file_upload: "Select specific files to upload",
    staging_dir_missing: "Staging batch directory does not exist or is unreadable",
    staging_dir_outside_scope: "Staging batch directory is outside allowed staging scope",
};

pub fn t(lang: Lang) -> &'static FilesText {
    match lang {
        Lang::Zh => &ZH_CN,
        Lang::En => &EN,
    }
}

// ---------------------------------------------------------------------------
// Parameterized strings (explicit two-branch formatting per language)
// ---------------------------------------------------------------------------

pub fn fmt_delete_title(lang: Lang, n: usize) -> String {
    match lang {
        Lang::Zh => format!("删除 {n} 个项目？"),
        Lang::En => {
            if n == 1 {
                "Delete 1 item?".to_owned()
            } else {
                format!("Delete {n} items?")
            }
        }
    }
}

pub fn fmt_delete_more(lang: Lang, rest: usize) -> String {
    match lang {
        Lang::Zh => format!("… 以及另外 {rest} 项"),
        Lang::En => format!("... and {rest} more"),
    }
}

pub fn fmt_item_count(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("{count} 项"),
        Lang::En => {
            if count == 1 {
                "1 item".to_owned()
            } else {
                format!("{count} items")
            }
        }
    }
}

/// W-14 selection summary: 「已选 远端 {a} · 本机 {b}」.
pub fn fmt_selected_summary(lang: Lang, a: usize, b: usize) -> String {
    match lang {
        Lang::Zh => format!("已选 远端 {a} · 本机 {b}"),
        Lang::En => format!("Selected: {a} remote, {b} local"),
    }
}

pub fn fmt_cancel_task_body(lang: Lang, name: &str) -> String {
    cancel_task_body(lang, name)
}

/// Cancel confirmation body naming the file and warning that partial chunks are
/// cleaned up and progress cannot be rolled back.
pub fn cancel_task_body(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("确定取消「{name}」吗？取消后已开始的分片会被清理且无法撤销进度。"),
        Lang::En => format!(
            "Cancel the transfer of {name}? Partial chunks already started will be cleaned up and progress cannot be undone."
        ),
    }
}

/// SAF selection staged and ready to upload into `target`.
pub fn fmt_saf_preparing_upload(lang: Lang, count: usize, target: &str) -> String {
    match lang {
        Lang::Zh => format!("已选择 {count} 个文件，准备上传到目标目录 {target}"),
        Lang::En => format!("Selected {count} files, preparing to upload to {target}"),
    }
}

/// Files skipped because one SAF batch exceeds SAF_MAX_SELECTION_FILES (200).
pub fn fmt_saf_skipped_over_limit(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("本次已跳过 {count} 个文件（超出单次上限 200）"),
        Lang::En => format!("Skipped {count} files this time (per-selection limit is 200)"),
    }
}

/// Combine a reason phrase/prefix field with an OS or protocol detail string.
pub fn fmt_error_with_detail(lang: Lang, reason: &str, detail: &str) -> String {
    match lang {
        Lang::Zh => format!("{reason}：{detail}"),
        Lang::En => format!("{reason}: {detail}"),
    }
}

pub fn fmt_item_failure(lang: Lang, rel_path: &str) -> String {
    match lang {
        Lang::Zh => format!("项目传输失败：{rel_path}"),
        Lang::En => format!("Item transfer failed: {rel_path}"),
    }
}

pub fn fmt_download_tasks_added(lang: Lang, added: usize) -> String {
    match lang {
        Lang::Zh => format!("已加入 {added} 个下载任务"),
        Lang::En => format!("Added {added} download tasks"),
    }
}

pub fn fmt_deleted_count(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Zh => format!("已删除 {count} 个项目"),
        Lang::En => format!("Deleted {count} items"),
    }
}

pub fn fmt_transfer_badge(lang: Lang, n: usize) -> String {
    transfer_badge(lang, n)
}

/// Viewer badge: 「传输中 {n}」.
pub fn transfer_badge(lang: Lang, n: usize) -> String {
    match lang {
        Lang::Zh => format!("传输中 {n}"),
        Lang::En => format!("Transferring {n}"),
    }
}

pub fn fmt_transfer_done(lang: Lang, name: &str) -> String {
    transfer_done(lang, name)
}

pub fn transfer_done(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("传输完成：{name}"),
        Lang::En => format!("Transfer complete: {name}"),
    }
}

pub fn fmt_transfer_failed(lang: Lang, name: &str) -> String {
    transfer_failed(lang, name)
}

/// Failure notification text. Do NOT show this (or call it) for user-cancelled
/// tasks; check `should_notify_transfer_failed` first.
pub fn transfer_failed(lang: Lang, name: &str) -> String {
    match lang {
        Lang::Zh => format!("传输失败：{name}"),
        Lang::En => format!("Transfer failed: {name}"),
    }
}

pub fn fmt_transfer_finished_summary(lang: Lang, ok: usize, failed: usize) -> String {
    transfer_finished_summary(lang, ok, failed)
}

pub fn transfer_finished_summary(lang: Lang, ok: usize, failed: usize) -> String {
    match lang {
        Lang::Zh => format!("传输完成：成功 {ok} 个，失败 {failed} 个"),
        Lang::En => format!("Transfers finished: {ok} succeeded, {failed} failed"),
    }
}

// ---------------------------------------------------------------------------
// Structured code / enum lookups (never compare translated strings)
// ---------------------------------------------------------------------------

/// Map an ASCII error/reason code to bilingual human-readable text.
pub fn error_text(lang: Lang, code: &str) -> &'static str {
    let t = t(lang);
    match code {
        "file_not_found" | "not_found" => t.err_not_found,
        "directory_not_found" => t.err_dir_not_found,
        "permission_denied" => t.err_permission_denied,
        "remote_forbidden" | "denied" | "forbidden" => t.err_remote_forbidden,
        "no_space" => t.err_no_space,
        "insufficient_space" => t.err_saf_insufficient_space,
        "connection_lost" | "unavailable" | "disconnected" => t.err_connection_lost,
        "too_many_requests" | "rate_limited" => t.err_too_many_requests,
        "busy" => t.err_busy,
        "invalid_name" | "invalid_folder_name" => t.err_invalid_name,
        "not_directory" => t.err_not_directory,
        "cancelled" | "canceled" => t.err_operation_cancelled,
        "exists" | "already_exists" => t.err_exists,
        "changed" | "source_changed" => t.err_changed,
        "protocol" | "bad_request" => t.err_protocol,
        "io" | "io_failed" | "internal" => t.err_io_failed,
        "uri_unreadable" => t.err_uri_unreadable,
        "too_large" => t.err_too_large,
        "invalid_uri" => t.err_invalid_uri,
        "unsupported" => t.err_unsupported,
        "timeout" | "timed_out" => t.err_timeout,
        "remote_not_writable" | "remote_path_not_writable" => t.err_remote_not_writable,
        _ => t.err_unknown,
    }
}

/// Map a numeric `wire::code` (`i32`) failure code to bilingual text.
pub fn wire_error_text(lang: Lang, code: i32) -> &'static str {
    let t = t(lang);
    match code {
        wire_code::OK => t.status_ok,
        wire_code::PROTOCOL => t.err_protocol,
        wire_code::DENIED => t.err_remote_forbidden,
        wire_code::NOT_FOUND => t.err_not_found,
        wire_code::EXISTS => t.err_exists,
        wire_code::NO_SPACE => t.err_no_space,
        wire_code::IO => t.err_io_failed,
        wire_code::BUSY => t.err_busy,
        wire_code::CHANGED => t.err_changed,
        wire_code::CANCELLED => t.err_operation_cancelled,
        _ => t.err_unknown,
    }
}

/// Map a protocol reason key (`wire::code::reason(code).1`) to text.
pub fn reason_key_text(lang: Lang, reason_key: &str) -> &'static str {
    error_text(lang, reason_key)
}

pub fn task_status_text(lang: Lang, status: TaskStatus) -> &'static str {
    let t = t(lang);
    match status {
        TaskStatus::Queued => t.state_queued,
        TaskStatus::Running => t.state_running,
        TaskStatus::Uploading => t.state_uploading,
        TaskStatus::Downloading => t.state_downloading,
        TaskStatus::Paused => t.state_paused,
        TaskStatus::Done => t.state_done,
        TaskStatus::Skipped => t.state_skipped,
        TaskStatus::Failed => t.state_failed,
        TaskStatus::Cancelled => t.state_cancelled,
    }
}

/// User-initiated cancellation must never surface a transfer-failed toast/notice.
pub const fn should_notify_transfer_failed(user_cancelled: bool) -> bool {
    !user_cancelled
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! collect_str_fields {
        ($z:expr, $en:expr, [$($field:ident),* $(,)?]) => {{
            // Exhaustive pattern (no `..`): compile error if any field is omitted
            // or named twice, so this list always covers every &'static str field.
            let FilesText {
                $( $field: _, )*
                delete_title: _,
                delete_more: _,
            } = ZH_CN;
            [ $( (stringify!($field), $z.$field, $en.$field) ),* ]
        }};
    }

    #[test]
    fn all_static_fields_are_nonempty_zh_and_pure_ascii_en() {
        let z = ZH_CN;
        let en = EN;
        let rows = collect_str_fields!(
            z,
            en,
            [
                delete_selected,
                delete_consequence,
                delete_confirm,
                page_title,
                banner_files_unsupported,
                banner_files_forbidden,
                reading_note,
                remote_computer,
                up,
                refresh,
                remote_roots_label,
                loading_remote_dir,
                dir_empty_note,
                new_folder,
                rename_selected,
                download_selected_to_local,
                new_folder_name_hint,
                new_name,
                rename_name_label,
                ok,
                rename_hint,
                mkdir_needs_subdir,
                local_section,
                upload_selected_to_remote,
                export_to_downloads_action,
                export_files_only,
                enable_all_files_settings,
                browse_public_storage_checkbox,
                enter_remote_subdir_first,
                transfer_tasks_header,
                clear_finished,
                no_transfer_tasks,
                folder_label,
                open,
                enter,
                upload_arrow,
                download_arrow,
                pause,
                resume,
                cancel,
                remove,
                upload,
                download,
                rename,
                delete,
                state_queued,
                state_running,
                state_uploading,
                state_downloading,
                state_paused,
                state_done,
                state_skipped,
                state_failed,
                state_cancelled,
                notice_duplicate_task,
                notice_upload_needs_subdir,
                notice_local_outside_scope,
                notice_upload_queued,
                notice_download_outside_scope,
                default_download_item,
                notice_nothing_to_download,
                notice_invalid_folder_name,
                notice_mkdir_working,
                notice_mkdir_done,
                notice_delete_select_valid,
                notice_deleting,
                notice_invalid_new_name,
                notice_cannot_rename_root,
                notice_renaming,
                notice_renamed,
                notice_select_export_file,
                notice_exporting,
                notice_export_thread_failed,
                notice_read_local_dir_failed,
                notice_open_local_dir_failed,
                notice_mkdir_failed,
                notice_partial_delete_failed,
                notice_rename_failed,
                status_ok,
                err_dir_not_found,
                err_not_found,
                err_permission_denied,
                err_remote_forbidden,
                err_remote_not_writable,
                err_no_space,
                err_connection_lost,
                err_too_many_requests,
                err_invalid_name,
                err_not_directory,
                err_operation_cancelled,
                err_exists,
                err_protocol,
                err_busy,
                err_io_failed,
                err_changed,
                err_unknown,
                err_timeout,
                err_unsupported,
                err_local_root_unset,
                err_local_root_unavailable,
                err_resolve_dir,
                err_outside_browse_scope,
                err_link_not_allowed,
                err_not_absolute,
                err_path_not_dir,
                err_path_empty_or_too_long,
                err_invalid_path_name,
                err_windows_invalid_name,
                err_too_many_entries,
                err_no_parent_dir,
                err_recursive_delete_required,
                err_target_root_not_dir,
                err_target_parent_not_dir,
                err_partial_replaced,
                err_cannot_upload_root,
                err_no_file_parent,
                err_path_invalid_chars,
                err_folder_too_many_items,
                err_file_count_limit,
                err_dir_no_content,
                err_source_outside_root,
                err_source_changed,
                err_remote_folder_invalid,
                err_no_unique_folder,
                err_folder_outside_download,
                err_invalid_task_key,
                err_target_not_dir,
                err_resume_offset_invalid_local,
                err_size_mismatch,
                err_target_is_dir,
                err_save_failed,
                err_item_failed,
                err_remote_too_many_items,
                err_remote_bad_name,
                err_remote_root_no_path,
                err_remote_name_separator,
                err_no_remote_listing,
                err_mkdir_bad_response,
                err_rename_bad_response,
                err_delete_bad_response,
                err_no_exists_result,
                err_remote_cleanup_timeout,
                err_remote_cleanup_refused,
                err_local_source_invalid,
                err_nothing_to_upload,
                err_remote_name_writing,
                err_remote_source_invalid,
                err_download_dir_invalid,
                err_no_upload_plan,
                err_upload_plan_mismatch,
                err_upload_start_refused,
                err_unexpected_upload_data,
                err_unknown_item_acked,
                err_duplicate_item_acked,
                err_read_source_failed,
                err_wait_ack_failed,
                err_no_download_manifest,
                err_manifest_mismatch,
                err_remote_source_changed,
                err_download_start_refused,
                err_remote_resume_invalid,
                err_receive_interrupted,
                err_unexpected_download_ack,
                err_out_of_order_item,
                err_data_for_dir,
                err_noncontiguous_data,
                err_chunk_too_large,
                err_write_local_failed,
                err_cleanup_temp_failed,
                export_err_file_missing,
                export_err_no_name,
                export_err_env_not_ready,
                export_err_android_only,
                export_err_no_resolver,
                export_err_no_downloads_dir,
                export_err_create_denied,
                export_err_no_output_stream,
                export_err_version,
                export_err_mkdir,
                export_err_copy,
                export_err_build_uri,
                export_err_parse_uri,
                export_err_create_meta,
                export_err_write_meta,
                export_err_fill_meta,
                export_err_open_local,
                export_err_read_local,
                export_err_buffer_alloc,
                export_err_write_downloads,
                export_err_flush,
                export_err_close,
                export_err_failed,
                remote_tab,
                local_tab,
                tasks_tab,
                transfer_tab,
                target_path,
                upload_selected,
                download_selected,
                pick_files_upload,
                pick_photos_upload,
                all_files_permission_advanced,
                advanced_storage_access,
                task_list,
                col_name,
                col_size,
                col_actions,
                browse_tap_hint,
                no_files,
                dir_empty,
                tasks_empty,
                view_only_files_reason,
                dir_upload_unsupported_reason,
                back_to_session,
                cancel_confirm_title,
                cancel_continue,
                cancel_keep,
                cancel_confirm_action,
                menu_download,
                menu_upload_here,
                menu_rename,
                menu_delete,
                menu_cancel,
                saf_picker_launch_failed,
                saf_picker_unsupported,
                saf_preparing,
                saf_selection_cancelled,
                saf_selection_interrupted,
                err_saf_insufficient_space,
                err_uri_unreadable,
                err_too_large,
                err_invalid_uri,
                saf_target_changed_discarded,
                saf_upload_needs_permission,
                notify_transfer_done_title,
                notify_transfer_failed_title,
                notify_transfer_cancelled_title,
                storage_settings_opened,
                storage_all_files_enabled,
                storage_settings_open_failed,
                storage_permission_granted,
                invalid_or_unwritable_name,
                dir_not_absolute,
                same_name_exists,
                scan_cancelled_label,
                select_specific_file_upload,
                staging_dir_missing,
                staging_dir_outside_scope,
            ]
        );
        let zf: Vec<&'static str> = rows.iter().map(|r| r.1).collect();
        let ef: Vec<&'static str> = rows.iter().map(|r| r.2).collect();
        assert_eq!(rows.len(), 248);
        assert_eq!(zf.len(), ef.len());
        for (i, (name, zh, en_s)) in rows.iter().enumerate() {
            assert!(!zh.trim().is_empty(), "ZH field {name} is empty");
            assert!(!en_s.trim().is_empty(), "EN field {name} is empty");
            assert!(
                en_s.is_ascii(),
                "EN field {name} is not pure ASCII: {en_s:?}"
            );
            assert_eq!(zh, &zf[i]);
            assert_eq!(en_s, &ef[i]);
        }
        assert!(t(Lang::Zh).page_title == ZH_CN.page_title);
        assert!(t(Lang::En).page_title == EN.page_title);
    }

    #[test]
    fn preserved_fn_fields_and_fmt_functions_match_and_are_ascii_in_en() {
        let z = ZH_CN;
        let en = EN;
        for n in [0usize, 1, 2, 100] {
            let ns = n.to_string();
            let zt = (z.delete_title)(n);
            let et = (en.delete_title)(n);
            assert!(!zt.is_empty() && zt.contains(&ns), "zh title: {zt}");
            assert!(et.is_ascii() && et.contains(&ns), "en title: {et}");

            let zm = (z.delete_more)(n);
            let em = (en.delete_more)(n);
            assert!(!zm.is_empty() && zm.contains(&ns), "zh more: {zm}");
            assert!(em.is_ascii() && em.contains(&ns), "en more: {em}");

            assert_eq!((z.delete_title)(n), fmt_delete_title(Lang::Zh, n));
            assert_eq!((en.delete_title)(n), fmt_delete_title(Lang::En, n));
            assert_eq!((z.delete_more)(n), fmt_delete_more(Lang::Zh, n));
            assert_eq!((en.delete_more)(n), fmt_delete_more(Lang::En, n));
        }
        // Exact compatibility with files_page.rs existing values and tests.
        assert_eq!(z.delete_selected, "删除选中");
        assert_eq!(z.delete_consequence, "删除后无法恢复");
        assert_eq!(z.delete_confirm, "确认删除");
        assert_eq!((z.delete_title)(3), "删除 3 个项目？");
        assert_eq!((z.delete_more)(97), "… 以及另外 97 项");
        assert_eq!((en.delete_title)(1), "Delete 1 item?");
        assert_eq!((en.delete_title)(2), "Delete 2 items?");

        fn check1(name: &str, f: impl Fn(Lang) -> String, p: &str) {
            assert!(p.is_ascii(), "test parameter must be ASCII: {p}");
            let en_s = f(Lang::En);
            assert!(en_s.is_ascii(), "{name} EN not ASCII: {en_s:?}");
            assert!(en_s.contains(p), "{name} EN {en_s:?} missing param {p:?}");
            let zh_s = f(Lang::Zh);
            assert!(!zh_s.trim().is_empty(), "{name} ZH empty");
            assert!(zh_s.contains(p), "{name} ZH {zh_s:?} missing param {p:?}");
        }
        fn check2(name: &str, f: impl Fn(Lang) -> String, p1: &str, p2: &str) {
            check1(name, |l| f(l), p1);
            check1(name, |l| f(l), p2);
        }

        check1("fmt_delete_title", |l| fmt_delete_title(l, 3), "3");
        check1("fmt_delete_more", |l| fmt_delete_more(l, 4), "4");
        check1("fmt_item_count", |l| fmt_item_count(l, 3), "3");
        check1("fmt_item_count_one", |l| fmt_item_count(l, 1), "1");
        check2(
            "fmt_selected_summary",
            |l| fmt_selected_summary(l, 3, 7),
            "3",
            "7",
        );
        check1(
            "fmt_cancel_task_body",
            |l| fmt_cancel_task_body(l, "test.txt"),
            "test.txt",
        );
        check1(
            "cancel_task_body",
            |l| cancel_task_body(l, "test.txt"),
            "test.txt",
        );
        check2(
            "fmt_saf_preparing_upload",
            |l| fmt_saf_preparing_upload(l, 3, "C:\\Test"),
            "3",
            "C:\\Test",
        );
        check1(
            "fmt_saf_skipped_over_limit",
            |l| fmt_saf_skipped_over_limit(l, 9),
            "9",
        );
        assert!(fmt_saf_skipped_over_limit(Lang::Zh, 9).contains("200"));
        assert!(fmt_saf_skipped_over_limit(Lang::En, 9).contains("200"));
        check2(
            "fmt_error_with_detail",
            |l| fmt_error_with_detail(l, "Disk error", "EIO"),
            "Disk error",
            "EIO",
        );
        check1(
            "fmt_item_failure",
            |l| fmt_item_failure(l, "sub/test.txt"),
            "sub/test.txt",
        );
        check1(
            "fmt_download_tasks_added",
            |l| fmt_download_tasks_added(l, 5),
            "5",
        );
        check1("fmt_deleted_count", |l| fmt_deleted_count(l, 6), "6");
        check1("fmt_transfer_badge", |l| fmt_transfer_badge(l, 2), "2");
        check1("transfer_badge", |l| transfer_badge(l, 4), "4");
        check1(
            "fmt_transfer_done",
            |l| fmt_transfer_done(l, "test.txt"),
            "test.txt",
        );
        check1(
            "transfer_done",
            |l| transfer_done(l, "test.txt"),
            "test.txt",
        );
        check1(
            "fmt_transfer_failed",
            |l| fmt_transfer_failed(l, "test.txt"),
            "test.txt",
        );
        check1(
            "transfer_failed",
            |l| transfer_failed(l, "test.txt"),
            "test.txt",
        );
        check2(
            "fmt_transfer_finished_summary",
            |l| fmt_transfer_finished_summary(l, 7, 2),
            "7",
            "2",
        );
        check2(
            "transfer_finished_summary",
            |l| transfer_finished_summary(l, 7, 2),
            "7",
            "2",
        );
    }

    #[test]
    fn safety_critical_strings_are_present_and_exact() {
        for lang in [Lang::Zh, Lang::En] {
            let tx = t(lang);
            for s in [
                tx.delete_selected,
                tx.delete_consequence,
                tx.delete_confirm,
                tx.cancel_confirm_title,
                tx.cancel_continue,
                tx.cancel_keep,
                tx.cancel_confirm_action,
                tx.saf_target_changed_discarded,
                tx.saf_upload_needs_permission,
                tx.saf_picker_unsupported,
                tx.storage_settings_opened,
            ] {
                assert!(!s.trim().is_empty(), "safety string empty for {lang:?}");
                if lang == Lang::En {
                    assert!(s.is_ascii(), "safety EN string not ASCII: {s}");
                }
            }
            let body = cancel_task_body(lang, "test.txt");
            assert!(body.contains("test.txt"));
            assert_eq!(body, fmt_cancel_task_body(lang, "test.txt"));
        }

        // Exact safety guarantees required by the spec.
        assert!(ZH_CN.delete_consequence.contains("无法恢复"));
        assert_eq!(ZH_CN.cancel_confirm_title, "取消这个传输任务？");
        assert!(
            cancel_task_body(Lang::Zh, "a.txt")
                .contains("取消后已开始的分片会被清理且无法撤销进度")
        );
    }

    #[test]
    fn structured_codes_and_task_states_render_cleanly() {
        let codes = [
            "file_not_found",
            "permission_denied",
            "no_space",
            "remote_forbidden",
            "connection_lost",
            "too_many_requests",
            "invalid_name",
            "not_directory",
            "cancelled",
            "insufficient_space",
            "uri_unreadable",
            "too_large",
            "invalid_uri",
            "io_failed",
            "exists",
            "changed",
            "busy",
            "protocol",
            "unsupported",
            "timeout",
            "future_unknown_code",
            "",
        ];
        for lang in [Lang::Zh, Lang::En] {
            for code in codes {
                let s = error_text(lang, code);
                assert!(!s.trim().is_empty(), "error_text({lang:?}, {code:?}) empty");
                if lang == Lang::En {
                    assert!(s.is_ascii(), "error_text EN not ASCII for {code}: {s}");
                }
            }
            for w in 0..=10 {
                let s = wire_error_text(lang, w);
                assert!(!s.trim().is_empty());
                if lang == Lang::En {
                    assert!(s.is_ascii(), "wire_error_text EN not ASCII: {s}");
                }
            }
            assert_eq!(
                reason_key_text(lang, "no_space"),
                error_text(lang, "no_space")
            );
            for st in [
                TaskStatus::Queued,
                TaskStatus::Running,
                TaskStatus::Uploading,
                TaskStatus::Downloading,
                TaskStatus::Paused,
                TaskStatus::Done,
                TaskStatus::Skipped,
                TaskStatus::Failed,
                TaskStatus::Cancelled,
            ] {
                let label = task_status_text(lang, st);
                assert!(!label.is_empty());
                if lang == Lang::En {
                    assert!(label.is_ascii());
                }
            }
        }

        // Distinct causes keep distinct user guidance.
        assert_ne!(
            error_text(Lang::En, "no_space"),
            error_text(Lang::En, "insufficient_space")
        );
        assert_ne!(
            error_text(Lang::En, "file_not_found"),
            error_text(Lang::En, "permission_denied")
        );
        assert_eq!(
            error_text(Lang::Zh, "insufficient_space"),
            "手机可用存储空间不足，需预留安全空间"
        );
        assert_eq!(
            error_text(Lang::Zh, "uri_unreadable"),
            "无法读取所选文件内容，文件可能已被移动或删除"
        );

        // User-cancelled transfers never raise failure notifications.
        assert!(!should_notify_transfer_failed(true));
        assert!(should_notify_transfer_failed(false));

        // Cross-language sanity checks for exact IA / SAF labels.
        assert_eq!(fmt_selected_summary(Lang::Zh, 3, 2), "已选 远端 3 · 本机 2");
        assert_eq!(
            ZH_CN.saf_picker_unsupported,
            "当前安装包不支持系统文件选择器，请使用高级存储访问或升级安装包"
        );
        assert_eq!(
            ZH_CN.saf_target_changed_discarded,
            "目标设备或目录已变化，已取消本次所选文件上传"
        );
        assert_eq!(
            ZH_CN.saf_upload_needs_permission,
            "本次上传需要会话与文件权限"
        );
        assert_eq!(ZH_CN.storage_all_files_enabled, "已开启全部文件访问权限");
        assert_eq!(ZH_CN.storage_settings_open_failed, "无法打开系统设置页面");
        assert_eq!(
            ZH_CN.storage_permission_granted,
            "已授予存储权限，可浏览公共目录"
        );
    }
}

pub fn fmt_cleanup_temp_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("清理临时文件失败：{:#}", p0),
        Lang::En => format!("Failed to clean up temp files: {:#}", p0),
    }
}

pub fn fmt_read_local_dir_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("读取本地目录失败：{:#}", p0),
        Lang::En => format!("Failed to read local directory: {:#}", p0),
    }
}

pub fn fmt_open_local_dir_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("无法打开本地目录：{:#}", p0),
        Lang::En => format!("Failed to open local directory: {:#}", p0),
    }
}

pub fn fmt_staging_file_missing(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("{}：暂存文件不存在", p0),
        Lang::En => format!("{}: staged file does not exist", p0),
    }
}

pub fn fmt_staging_not_regular_file(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("{}：不是安全的普通文件", p0),
        Lang::En => format!("{}: not a safe regular file", p0),
    }
}

pub fn fmt_staging_outside_batch(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("{}：文件不在本批次暂存目录内", p0),
        Lang::En => format!("{}: file is outside this batch staging directory", p0),
    }
}

pub fn fmt_staging_enqueue_failed(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("{}：入队失败或重复任务", p0),
        Lang::En => format!("{}: enqueue failed or duplicate task", p0),
    }
}

pub fn fmt_mkdir_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("新建文件夹失败：{:#}", p0),
        Lang::En => format!("Failed to create folder: {:#}", p0),
    }
}

pub fn fmt_partial_delete_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("部分删除失败：{}", p0),
        Lang::En => format!("Some items failed to delete: {}", p0),
    }
}

pub fn fmt_rename_failed_detail(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("重命名失败：{:#}", p0),
        Lang::En => format!("Failed to rename: {:#}", p0),
    }
}

pub fn fmt_exported_to_downloads(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("已导出到系统下载目录：{}", p0),
        Lang::En => format!("Exported to system Downloads: {}", p0),
    }
}

pub fn fmt_link_or_reparse_denied(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("不允许通过链接或重解析点访问：{}", p0),
        Lang::En => format!(
            "Access through links or reparse points is not allowed: {}",
            p0
        ),
    }
}

pub fn fmt_path_invalid_name(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("路径包含非法名称：{}", p0),
        Lang::En => format!("Path contains an invalid name: {}", p0),
    }
}

pub fn fmt_windows_reserved_name(lang: Lang, p0: impl std::fmt::Display) -> String {
    match lang {
        Lang::Zh => format!("路径名称在 Windows 上不可用：{}", p0),
        Lang::En => format!("Path name is not usable on Windows: {}", p0),
    }
}
