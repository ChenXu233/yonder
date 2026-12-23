//! W-12 unified notice queue and clipboard overlay pure helpers (pure `std`).
//!
//! Wired into `lib.rs` as `mod notices;`. Root `ui_body` maps `Language` to
//! `TextLang::{Zh, En}` and converts items to `ui::notices_ui::UiNoticeItem`.

// Pure queue also keeps standalone helpers exercised mainly by tests.
#![allow(dead_code)]

use std::time::{Duration, Instant};

pub const DEFAULT_MAX_ITEMS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextLang {
    Zh,
    En,
}

impl TextLang {
    pub fn is_zh(self) -> bool {
        matches!(self, TextLang::Zh)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

pub fn default_ttl(level: NoticeLevel) -> Duration {
    match level {
        NoticeLevel::Info => Duration::from_secs(5),
        NoticeLevel::Warning => Duration::from_secs(8),
        NoticeLevel::Error => Duration::from_secs(12),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeAction {
    RetryScreen(i32),
    RetryPip(Option<i32>),
    RetryCamera(i32),
    RetryMic,
    RetryMicPermission,
    OpenSettings,
    RetryStorageSettings,
    RetryPullClipboard,
    OpenClipboardCard,
    RetryListRefresh,
    RetryPrefsSave,
    OpenDeviceList,
    Relogin,
    RequestNotifications,
    /// Opens the transfer list/page (reused by W-14 file transfer notices).
    OpenTransferList,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoticeCode {
    MicPermWaiting,
    MicPermRetryable,
    MicPermPermanent,
    MicCapUnsupported,
    MicNoPermission,
    MicEnableFailed,
    MicUplinkRefused,
    ScreenSwitchFailed,
    PipSwitchFailed,
    CameraOpenFailed,
    DisplayActionFailed,
    StorageSettingsOpened,
    StorageSettingsFailed,
    StorageAccessGranted,
    ClipboardPullRequested,
    ClipboardPullFailed,
    ClipboardDownloadDone,
    ClipboardDownloadFailed,
    PrefsSaveFailed,
    ListRefreshFailed,
    DeepLinkInvalid,
    TransportError,
    ConnectionNotice,
    AnnotateFailed,
    EditorOpenFailed,
    InputSendFailed,
    ControlRequestFailed,
    TransferFgUnavailable,
    TransferTimeoutWarning,
    TransferFinished,
    TransferFailedNotice,
    NotificationPermOptional,
    /// WaitNegotiation pending mic enable exceeded 10s without gate becoming Ready.
    MicNegotiationTimeout,
    /// SAF picker missing/unlaunchable; local directory upload still works.
    SafPickerUnavailable,
    /// SAF upload requested from roots/no permission.
    SafUploadTargetInvalid,
    /// SAF selection discarded because target device or remote dir changed.
    SafTargetDiscarded,
    /// Part of a SAF selection skipped/failed or selection interrupted.
    SafSelectionIncomplete,
}

impl NoticeCode {
    pub const ALL: [NoticeCode; 37] = [
        NoticeCode::MicPermWaiting,
        NoticeCode::MicPermRetryable,
        NoticeCode::MicPermPermanent,
        NoticeCode::MicCapUnsupported,
        NoticeCode::MicNoPermission,
        NoticeCode::MicEnableFailed,
        NoticeCode::MicUplinkRefused,
        NoticeCode::ScreenSwitchFailed,
        NoticeCode::PipSwitchFailed,
        NoticeCode::CameraOpenFailed,
        NoticeCode::DisplayActionFailed,
        NoticeCode::StorageSettingsOpened,
        NoticeCode::StorageSettingsFailed,
        NoticeCode::StorageAccessGranted,
        NoticeCode::ClipboardPullRequested,
        NoticeCode::ClipboardPullFailed,
        NoticeCode::ClipboardDownloadDone,
        NoticeCode::ClipboardDownloadFailed,
        NoticeCode::PrefsSaveFailed,
        NoticeCode::ListRefreshFailed,
        NoticeCode::DeepLinkInvalid,
        NoticeCode::TransportError,
        NoticeCode::ConnectionNotice,
        NoticeCode::AnnotateFailed,
        NoticeCode::EditorOpenFailed,
        NoticeCode::InputSendFailed,
        NoticeCode::ControlRequestFailed,
        NoticeCode::TransferFgUnavailable,
        NoticeCode::TransferTimeoutWarning,
        NoticeCode::TransferFinished,
        NoticeCode::TransferFailedNotice,
        NoticeCode::NotificationPermOptional,
        NoticeCode::MicNegotiationTimeout,
        NoticeCode::SafPickerUnavailable,
        NoticeCode::SafUploadTargetInvalid,
        NoticeCode::SafTargetDiscarded,
        NoticeCode::SafSelectionIncomplete,
    ];
}

pub fn notice_text(code: NoticeCode, lang: TextLang) -> &'static str {
    let (zh, en) = notice_pair(code);
    if lang.is_zh() { zh } else { en }
}

fn notice_pair(code: NoticeCode) -> (&'static str, &'static str) {
    match code {
        NoticeCode::MicPermWaiting => (
            "正在等待麦克风权限授权，请在系统弹窗中允许",
            "Waiting for microphone permission. Allow it in the system dialog.",
        ),
        NoticeCode::MicPermRetryable => (
            "麦克风权限被拒绝，点按重试重新申请",
            "Microphone permission denied. Tap Retry to request it again.",
        ),
        NoticeCode::MicPermPermanent => (
            "麦克风权限已被永久拒绝，请前往系统设置开启",
            "Microphone permission is permanently denied. Open system settings to enable it.",
        ),
        NoticeCode::MicCapUnsupported => (
            "被控端未协商麦克风编码或不支持麦克风，无法开启",
            "Host did not negotiate microphone audio or does not support mic uplink.",
        ),
        NoticeCode::MicNoPermission => (
            "当前会话未获被控端麦克风权限，无法开启麦克风",
            "This session lacks microphone permission from the host. Request access first.",
        ),
        NoticeCode::MicEnableFailed => (
            "麦克风开启失败，点按重试",
            "Failed to enable microphone. Tap Retry to try again.",
        ),
        NoticeCode::MicUplinkRefused => (
            "被控端拒绝了麦克风上行，请检查被控端设置",
            "Host refused microphone uplink. Check microphone settings on the host.",
        ),
        NoticeCode::ScreenSwitchFailed => (
            "切换主屏幕失败，点按重试",
            "Failed to switch main screen. Tap Retry to try again.",
        ),
        NoticeCode::PipSwitchFailed => (
            "切换小窗画面失败，点按重试",
            "Failed to switch picture-in-picture screen. Tap Retry to try again.",
        ),
        NoticeCode::CameraOpenFailed => (
            "打开摄像头失败，点按重试",
            "Failed to open camera. Tap Retry to try again.",
        ),
        NoticeCode::DisplayActionFailed => (
            "显示设置操作失败，请重试",
            "Display action failed. Please try again.",
        ),
        NoticeCode::StorageSettingsOpened => (
            "已打开存储权限设置，授权后返回即可",
            "Storage settings opened. Grant access and return to the app.",
        ),
        NoticeCode::StorageSettingsFailed => (
            "无法打开存储权限设置，点按重试",
            "Could not open storage settings. Tap Retry to try again.",
        ),
        NoticeCode::StorageAccessGranted => (
            "已获得文件存储访问权限",
            "All files access has been granted.",
        ),
        NoticeCode::ClipboardPullRequested => (
            "正在从被控端拉取剪贴板文件...",
            "Requesting clipboard files from host...",
        ),
        NoticeCode::ClipboardPullFailed => (
            "拉取剪贴板内容失败，点按重试",
            "Failed to pull clipboard content. Tap Retry to try again.",
        ),
        NoticeCode::ClipboardDownloadDone => (
            "剪贴板文件下载完成，点按查看",
            "Clipboard download finished. Tap to view.",
        ),
        NoticeCode::ClipboardDownloadFailed => (
            "剪贴板文件下载失败，点按重试",
            "Clipboard download failed. Tap to retry.",
        ),
        NoticeCode::PrefsSaveFailed => (
            "偏好设置保存失败，点按重试保存",
            "Failed to save preferences. Tap Retry to save again.",
        ),
        NoticeCode::ListRefreshFailed => (
            "设备列表刷新失败，点按重试",
            "Failed to refresh device list. Tap Retry to try again.",
        ),
        NoticeCode::DeepLinkInvalid => (
            "链接无效或参数不完整，请检查链接",
            "Invalid or incomplete link. Check the link and try again.",
        ),
        NoticeCode::TransportError => (
            "连接传输出现异常，正在尝试恢复",
            "Transport error detected. Attempting to recover.",
        ),
        NoticeCode::ConnectionNotice => (
            "连接状态发生变化，请留意当前会话状态",
            "Connection state changed. Check the current session status.",
        ),
        NoticeCode::AnnotateFailed => (
            "标注操作失败，请重试",
            "Annotation action failed. Please try again.",
        ),
        NoticeCode::EditorOpenFailed => (
            "打开文本编辑器失败，请重试",
            "Failed to open text editor. Please try again.",
        ),
        NoticeCode::InputSendFailed => (
            "输入发送失败，请检查连接后重试",
            "Failed to send input. Check the connection and retry.",
        ),
        NoticeCode::ControlRequestFailed => (
            "申请控制未成功，请检查会话权限或连接状态",
            "Control request was not accepted. Check session permission or connection.",
        ),
        NoticeCode::TransferFgUnavailable => (
            "后台传输保活服务不可用，传输将在应用内继续",
            "Background transfer service unavailable. Transfers continue in-app.",
        ),
        NoticeCode::TransferTimeoutWarning => (
            "后台传输接近系统时限，请保持应用在前台完成传输",
            "Background transfer is nearing the system time limit. Keep the app in foreground.",
        ),
        NoticeCode::TransferFinished => (
            "文件传输已完成，点按查看传输列表",
            "File transfer finished. Tap to open the transfer list.",
        ),
        NoticeCode::TransferFailedNotice => (
            "部分文件传输失败，点按查看传输详情",
            "Some file transfers failed. Tap to open the transfer list.",
        ),
        NoticeCode::NotificationPermOptional => (
            "通知权限未开启，不影响传输，可点按开启完成提醒",
            "Notifications are off. Transfers still work; tap to enable completion alerts.",
        ),
        NoticeCode::MicNegotiationTimeout => (
            "等待麦克风协商超时，请检查连接后重试",
            "Microphone negotiation timed out. Check the connection and retry.",
        ),
        NoticeCode::SafPickerUnavailable => (
            "系统文件选择器不可用，可改用「本机」目录上传",
            "System file picker unavailable; upload from the Local tab",
        ),
        NoticeCode::SafUploadTargetInvalid => (
            "请先进入远端具体目录并确认文件权限后再上传",
            "Open a specific remote folder and check file permission before uploading",
        ),
        NoticeCode::SafTargetDiscarded => (
            "目标设备或目录已变化，本次所选文件未上传",
            "Target device or folder changed; selected files were not uploaded",
        ),
        NoticeCode::SafSelectionIncomplete => (
            "部分所选文件未加入上传",
            "Some selected files were not added to upload",
        ),
    }
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub id: u64,
    pub key: String,
    pub level: NoticeLevel,
    pub code: NoticeCode,
    /// Raw error chain (anyhow / host message); UI collapses by default.
    pub detail: Option<String>,
    pub created: Instant,
    pub ttl: Option<Duration>,
    pub persistent: bool,
    pub session_gen: u64,
    pub action: Option<NoticeAction>,
    pub expanded: bool,
}

pub struct NoticeQueue {
    items: Vec<Notice>,
    next_id: u64,
    max_items: usize,
    suppressed: Vec<(String, NoticeCode)>,
}

impl Default for NoticeQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl NoticeQueue {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
            max_items: DEFAULT_MAX_ITEMS,
            suppressed: Vec::new(),
        }
    }

    pub fn max_items(&self) -> usize {
        self.max_items
    }

    pub fn set_max_items(&mut self, max_items: usize) {
        self.max_items = max_items;
        self.enforce_capacity();
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Insert or update in place by `key`. Same `code` AND `level` keeps `created`
    /// (polling never extends TTL); a changed `code` or `level` refreshes `created`
    /// and collapses `detail`. Capacity eviction never touches `persistent` items.
    pub fn upsert_at(
        &mut self,
        now: Instant,
        key: &str,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        ttl: Option<Duration>,
        persistent: bool,
        session_gen: u64,
        action: Option<NoticeAction>,
    ) -> u64 {
        if let Some(pos) = self.items.iter().position(|n| n.key == key) {
            let id = self.items[pos].id;
            let item = &mut self.items[pos];
            if item.code != code || item.level != level {
                item.created = now;
                item.expanded = false;
            }
            item.level = level;
            item.code = code;
            item.detail = detail;
            item.ttl = ttl;
            item.persistent = persistent;
            item.session_gen = session_gen;
            item.action = action;
            self.enforce_capacity();
            return id;
        }
        let id = self.alloc_id();
        self.items.push(Notice {
            id,
            key: key.to_owned(),
            level,
            code,
            detail,
            created: now,
            ttl,
            persistent,
            session_gen,
            action,
            expanded: false,
        });
        self.enforce_capacity();
        id
    }

    /// Push a fresh event with a unique generated key (never merges with older events).
    pub fn push(
        &mut self,
        now: Instant,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        ttl: Option<Duration>,
        session_gen: u64,
        action: Option<NoticeAction>,
    ) -> u64 {
        let key = format!("event-{}", self.next_id);
        self.upsert_at(
            now,
            &key,
            level,
            code,
            detail,
            ttl,
            false,
            session_gen,
            action,
        )
    }

    /// `push` with `Some(default_ttl(level))` and `persistent = false`.
    pub fn push_default_ttl(
        &mut self,
        now: Instant,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        session_gen: u64,
        action: Option<NoticeAction>,
    ) -> u64 {
        let ttl = Some(default_ttl(level));
        self.push(now, level, code, detail, ttl, session_gen, action)
    }

    /// Bind a condition-bound notice to `active`. `active = false` removes the item
    /// immediately and resets any user-dismiss suppression for `key` (condition cycle ended).
    /// `active = true` upserts unless user dismissed the exact same `(key, code)` in this cycle.
    pub fn sync_condition(
        &mut self,
        now: Instant,
        key: &str,
        active: bool,
        level: NoticeLevel,
        code: NoticeCode,
        detail: Option<String>,
        ttl: Option<Duration>,
        persistent: bool,
        session_gen: u64,
        action: Option<NoticeAction>,
    ) -> Option<u64> {
        if !active {
            self.items.retain(|n| n.key != key);
            self.suppressed.retain(|(k, _)| k != key);
            return None;
        }
        if self.suppressed.iter().any(|(k, c)| k == key && *c == code) {
            return None;
        }
        // A different code for the same key means the condition itself changed: un-suppress.
        self.suppressed.retain(|(k, _)| k != key);
        Some(self.upsert_at(
            now,
            key,
            level,
            code,
            detail,
            ttl,
            persistent,
            session_gen,
            action,
        ))
    }

    /// User-initiated close (X button). Removes the item and suppresses the same
    /// `(key, code)` from re-appearing via `sync_condition` until condition goes false.
    pub fn dismiss(&mut self, id: u64) -> Option<String> {
        let pos = self.items.iter().position(|n| n.id == id)?;
        let removed = self.items.remove(pos);
        let entry = (removed.key.clone(), removed.code);
        if !self.suppressed.contains(&entry) {
            if self.suppressed.len() >= 64 {
                self.suppressed.remove(0);
            }
            self.suppressed.push(entry);
        }
        Some(removed.key)
    }

    /// Programmatic clear by source key. Also clears suppression for `key` so a
    /// subsequent condition cycle can show a fresh notice.
    pub fn dismiss_key(&mut self, key: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|n| n.key != key);
        self.suppressed.retain(|(k, _)| k != key);
        before != self.items.len()
    }

    /// Clear items belonging to session `session_gen`. `session_gen == 0` is global
    /// and never cleared (passing 0 is a no-op); global items survive session cleanup.
    pub fn dismiss_session(&mut self, session_gen: u64) -> usize {
        if session_gen == 0 {
            return 0;
        }
        let before = self.items.len();
        self.items
            .retain(|n| !(n.session_gen == session_gen && n.session_gen != 0));
        before - self.items.len()
    }

    pub fn toggle_expanded(&mut self, id: u64) -> bool {
        if let Some(item) = self.items.iter_mut().find(|n| n.id == id) {
            item.expanded = !item.expanded;
            return item.expanded;
        }
        false
    }

    /// Remove non-persistent items whose TTL elapsed, then enforce capacity.
    pub fn expire_at(&mut self, now: Instant) {
        self.items.retain(|n| {
            if n.persistent {
                return true;
            }
            match n.ttl {
                Some(ttl) => now.saturating_duration_since(n.created) < ttl,
                None => true,
            }
        });
        self.enforce_capacity();
    }

    pub fn items(&self) -> &[Notice] {
        &self.items
    }

    /// Newest-first view (`created` desc, then `id` desc for deterministic ties).
    pub fn visible_items(&self) -> Vec<&Notice> {
        let mut out: Vec<&Notice> = self.items.iter().collect();
        out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
        out
    }

    pub fn get_key(&self, key: &str) -> Option<&Notice> {
        self.items.iter().find(|n| n.key == key)
    }

    pub fn get(&self, id: u64) -> Option<&Notice> {
        self.items.iter().find(|n| n.id == id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn enforce_capacity(&mut self) {
        while self.items.len() > self.max_items {
            let mut oldest: Option<usize> = None;
            for (i, n) in self.items.iter().enumerate() {
                if n.persistent {
                    continue;
                }
                match oldest {
                    None => oldest = Some(i),
                    Some(j) if n.created < self.items[j].created => oldest = Some(i),
                    _ => {}
                }
            }
            match oldest {
                Some(i) => {
                    self.items.remove(i);
                }
                // Only persistent items remain: never evict persistent ones.
                None => break,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardCardMode {
    Expanded,
    Capsule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardBackStep {
    CollapseToCapsule,
    PassThrough,
}

/// Only an expanded card with expanded content blocks remote touch input.
/// `Capsule` (progress pill) never blocks; `clipboard_note` is NOT an input here.
pub fn clipboard_overlay_blocks_input(mode: ClipboardCardMode, has_expanded_content: bool) -> bool {
    matches!(mode, ClipboardCardMode::Expanded) && has_expanded_content
}

/// Back handling input for W-03 `compute_back`: Expanded collapses to Capsule and
/// consumes Back; Capsule passes Back through (does not hide download state).
pub fn clipboard_back_step(mode: ClipboardCardMode) -> ClipboardBackStep {
    match mode {
        ClipboardCardMode::Expanded => ClipboardBackStep::CollapseToCapsule,
        ClipboardCardMode::Capsule => ClipboardBackStep::PassThrough,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn at(base: Instant, secs: u64) -> Instant {
        base + Duration::from_secs(secs)
    }

    #[test]
    fn text_lang_and_default_ttl_values() {
        assert!(TextLang::Zh.is_zh());
        assert!(!TextLang::En.is_zh());
        assert_eq!(default_ttl(NoticeLevel::Info), Duration::from_secs(5));
        assert_eq!(default_ttl(NoticeLevel::Warning), Duration::from_secs(8));
        assert_eq!(default_ttl(NoticeLevel::Error), Duration::from_secs(12));
        assert_eq!(NoticeQueue::new().max_items(), 8);
        assert_eq!(NoticeQueue::new().len(), 0);
        assert!(NoticeQueue::new().is_empty());
    }

    #[test]
    fn all_notice_codes_have_nonempty_zh_and_pure_ascii_en() {
        assert_eq!(NoticeCode::ALL.len(), 37);
        let mut seen = HashSet::new();
        for code in NoticeCode::ALL {
            assert!(seen.insert(code), "duplicate code in ALL: {code:?}");
            let zh = notice_text(code, TextLang::Zh);
            let en = notice_text(code, TextLang::En);
            assert!(!zh.trim().is_empty(), "empty zh for {code:?}");
            assert!(!en.trim().is_empty(), "empty en for {code:?}");
            assert_ne!(zh, en, "zh and en identical for {code:?}");
            assert!(en.is_ascii(), "non-ascii en text for {code:?}: {en}");
            assert!(
                en.chars().all(|c| !c.is_control()),
                "control char in en: {en}"
            );
            assert!(!en.contains('…'), "ellipsis char in en: {en}");
        }
    }

    #[test]
    fn upsert_same_code_and_level_does_not_refresh_created_or_ttl() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let id = q.upsert_at(
            t0,
            "transport",
            NoticeLevel::Warning,
            NoticeCode::TransportError,
            Some("err-1".into()),
            Some(Duration::from_secs(5)),
            false,
            1,
            Some(NoticeAction::OpenDeviceList),
        );
        for s in [1, 2, 3, 4] {
            let same_id = q.upsert_at(
                at(t0, s),
                "transport",
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                Some(format!("err-{s}")),
                Some(Duration::from_secs(5)),
                false,
                1,
                Some(NoticeAction::OpenDeviceList),
            );
            assert_eq!(same_id, id);
        }
        let item = q.get_key("transport").unwrap();
        assert_eq!(item.created, t0, "created must not be refreshed by polling");
        assert_eq!(
            item.detail.as_deref(),
            Some("err-4"),
            "detail still updates in place"
        );
        q.expire_at(at(t0, 4) + Duration::from_millis(999));
        assert!(q.get_key("transport").is_some(), "not yet at 5s TTL");
        q.expire_at(at(t0, 5));
        assert!(
            q.get_key("transport").is_none(),
            "expired at original 5s TTL"
        );
    }

    #[test]
    fn upsert_code_or_level_change_refreshes_created_and_collapses_detail() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let id = q.upsert_at(
            t0,
            "screen",
            NoticeLevel::Warning,
            NoticeCode::ScreenSwitchFailed,
            Some("raw jni error".into()),
            Some(Duration::from_secs(8)),
            false,
            2,
            Some(NoticeAction::RetryScreen(1)),
        );
        assert!(q.toggle_expanded(id));
        assert!(q.get(id).unwrap().expanded);

        // Same code, different level: refreshes created and collapses detail.
        q.upsert_at(
            at(t0, 3),
            "screen",
            NoticeLevel::Error,
            NoticeCode::ScreenSwitchFailed,
            Some("raw 2".into()),
            Some(Duration::from_secs(12)),
            false,
            2,
            Some(NoticeAction::RetryScreen(2)),
        );
        let item = q.get_key("screen").unwrap();
        assert_eq!(item.id, id);
        assert_eq!(item.created, at(t0, 3));
        assert!(!item.expanded);

        // Different code: also refreshes created and collapses detail.
        assert!(q.toggle_expanded(id));
        q.upsert_at(
            at(t0, 9),
            "screen",
            NoticeLevel::Error,
            NoticeCode::PipSwitchFailed,
            None,
            None,
            false,
            2,
            None,
        );
        let item = q.get_key("screen").unwrap();
        assert_eq!(item.id, id);
        assert_eq!(item.created, at(t0, 9));
        assert_eq!(item.code, NoticeCode::PipSwitchFailed);
        assert_eq!(item.action, None);
        assert!(!item.expanded);
    }

    #[test]
    fn expire_at_respects_persistent_and_none_ttl() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        q.upsert_at(
            t0,
            "p",
            NoticeLevel::Error,
            NoticeCode::PrefsSaveFailed,
            None,
            Some(Duration::from_secs(1)),
            true,
            0,
            None,
        );
        q.upsert_at(
            t0,
            "no-ttl",
            NoticeLevel::Error,
            NoticeCode::TransportError,
            None,
            None,
            false,
            0,
            None,
        );
        q.upsert_at(
            t0,
            "ttl",
            NoticeLevel::Error,
            NoticeCode::TransportError,
            None,
            Some(Duration::from_secs(1)),
            false,
            0,
            None,
        );
        q.expire_at(at(t0, 10_000));
        assert!(q.get_key("p").is_some(), "persistent ignores ttl");
        assert!(
            q.get_key("no-ttl").is_some(),
            "ttl=None never expires by ttl"
        );
        assert!(q.get_key("ttl").is_none());
    }

    #[test]
    fn sync_condition_removes_immediately_when_inactive() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let id = q
            .sync_condition(
                t0,
                "transport-err",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                Some("connect refused".into()),
                None,
                true,
                5,
                None,
            )
            .expect("active condition inserts");
        q.expire_at(at(t0, 100_000));
        assert_eq!(
            q.get_key("transport-err").map(|n| n.id),
            Some(id),
            "condition item survives without TTL"
        );

        // Re-sync same condition is in-place.
        assert_eq!(
            q.sync_condition(
                at(t0, 10),
                "transport-err",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                5,
                None,
            ),
            Some(id)
        );
        // Condition turns false -> removed immediately.
        assert_eq!(
            q.sync_condition(
                at(t0, 11),
                "transport-err",
                false,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                5,
                None,
            ),
            None
        );
        assert!(q.is_empty());
    }

    #[test]
    fn dismiss_suppresses_same_condition_code_until_condition_false() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let args = |level: NoticeLevel, code: NoticeCode| (level, code);
        let (lvl, code) = args(NoticeLevel::Warning, NoticeCode::TransportError);
        let id = q
            .sync_condition(t0, "cond", true, lvl, code, None, None, true, 1, None)
            .unwrap();

        // Manual dismiss returns the key for caller reference and removes item.
        assert_eq!(q.dismiss(id).as_deref(), Some("cond"));
        assert!(q.is_empty());
        assert_eq!(q.dismiss(id), None, "dismiss unknown id is a no-op");

        // Same condition cycle and same code: suppressed, does NOT re-pop.
        assert_eq!(
            q.sync_condition(
                at(t0, 1),
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None
            ),
            None
        );
        assert!(q.is_empty());

        // Same code even with different level is still same suppressed (key, code).
        assert_eq!(
            q.sync_condition(
                at(t0, 2),
                "cond",
                true,
                NoticeLevel::Error,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None
            ),
            None
        );

        // Condition goes false -> clears suppression.
        q.sync_condition(
            at(t0, 3),
            "cond",
            false,
            NoticeLevel::Warning,
            NoticeCode::TransportError,
            None,
            None,
            true,
            1,
            None,
        );
        // Condition becomes true again -> reappears.
        let id2 = q
            .sync_condition(
                at(t0, 4),
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None,
            )
            .expect("reappears after condition reset");
        assert!(q.get(id2).is_some());
    }

    #[test]
    fn dismiss_suppression_does_not_hide_changed_condition_code() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let id = q
            .sync_condition(
                t0,
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None,
            )
            .unwrap();
        q.dismiss(id);
        // Condition mutated to a different code: show new info rather than hiding it.
        let id2 = q
            .sync_condition(
                at(t0, 1),
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::ConnectionNotice,
                None,
                None,
                true,
                1,
                None,
            )
            .expect("new code shows");
        assert_eq!(
            q.get_key("cond").map(|n| n.code),
            Some(NoticeCode::ConnectionNotice)
        );
        // Switching back to previously suppressed code in same unbroken cycle is not permanently blocked by stale entries.
        q.dismiss(id2);
        assert!(
            q.sync_condition(
                at(t0, 2),
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None
            )
            .is_some()
        );
    }

    #[test]
    fn dismiss_key_clears_suppression_and_item() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let id = q
            .sync_condition(
                t0,
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None,
            )
            .unwrap();
        q.dismiss(id);
        assert!(
            !q.dismiss_key("cond"),
            "already dismissed so nothing removed"
        );
        assert!(
            q.sync_condition(
                at(t0, 1),
                "cond",
                true,
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                1,
                None
            )
            .is_some()
        );
        assert!(q.dismiss_key("cond"));
        assert!(q.get_key("cond").is_none());
    }

    #[test]
    fn capacity_eviction_evicts_oldest_non_persistent_only() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        // Two persistent items (one very old) plus 8 non-persistent = 10 items, cap 8.
        q.upsert_at(
            t0,
            "global-prefs",
            NoticeLevel::Warning,
            NoticeCode::PrefsSaveFailed,
            None,
            None,
            true,
            0,
            Some(NoticeAction::RetryPrefsSave),
        );
        q.upsert_at(
            t0,
            "cond-wait",
            NoticeLevel::Info,
            NoticeCode::MicPermWaiting,
            None,
            None,
            true,
            1,
            None,
        );
        for i in 0..8u64 {
            let key = format!("item-{i}");
            q.upsert_at(
                at(t0, i + 1),
                &key,
                NoticeLevel::Info,
                NoticeCode::ConnectionNotice,
                None,
                Some(Duration::from_secs(60)),
                false,
                1,
                None,
            );
            // Upsert polls must not make item-0 newer than item-7.
            q.upsert_at(
                at(t0, 100 + i),
                &key,
                NoticeLevel::Info,
                NoticeCode::ConnectionNotice,
                Some("poll".into()),
                Some(Duration::from_secs(60)),
                false,
                1,
                None,
            );
        }
        assert_eq!(q.len(), 8, "capped at max_items={}", q.max_items());
        assert!(
            q.get_key("global-prefs").is_some(),
            "persistent never capacity-evicted"
        );
        assert!(
            q.get_key("cond-wait").is_some(),
            "persistent never capacity-evicted"
        );
        assert!(
            q.get_key("item-0").is_none(),
            "oldest non-persistent evicted"
        );
        assert!(
            q.get_key("item-1").is_none(),
            "second oldest non-persistent evicted"
        );
        for i in 2..8 {
            assert!(q.get_key(&format!("item-{i}")).is_some(), "item-{i} kept");
        }
    }

    #[test]
    fn capacity_with_more_persistent_than_max_keeps_all_persistent() {
        let mut q = NoticeQueue::new();
        q.set_max_items(3);
        let t0 = at(Instant::now(), 0);
        for i in 0..5u64 {
            q.upsert_at(
                t0,
                &format!("p{i}"),
                NoticeLevel::Warning,
                NoticeCode::TransportError,
                None,
                None,
                true,
                0,
                None,
            );
        }
        q.upsert_at(
            t0,
            "temp",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            Some(Duration::from_secs(5)),
            false,
            0,
            None,
        );
        assert_eq!(
            q.len(),
            5,
            "only transient overflow is evicted, persistent all stay"
        );
        assert!(q.get_key("temp").is_none());
        for i in 0..5 {
            assert!(q.get_key(&format!("p{i}")).is_some());
        }
    }

    #[test]
    fn dismiss_session_protects_session_gen_zero_prefs_warning() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        q.upsert_at(
            t0,
            "prefs-save",
            NoticeLevel::Warning,
            NoticeCode::PrefsSaveFailed,
            Some("io".into()),
            Some(Duration::from_secs(10)),
            false,
            0,
            Some(NoticeAction::RetryPrefsSave),
        );
        q.upsert_at(
            t0,
            "other-global",
            NoticeLevel::Info,
            NoticeCode::StorageAccessGranted,
            None,
            None,
            false,
            0,
            None,
        );
        q.upsert_at(
            t0,
            "s7-a",
            NoticeLevel::Error,
            NoticeCode::ScreenSwitchFailed,
            None,
            None,
            false,
            7,
            Some(NoticeAction::RetryScreen(0)),
        );
        q.upsert_at(
            t0,
            "s7-b",
            NoticeLevel::Error,
            NoticeCode::CameraOpenFailed,
            None,
            None,
            false,
            7,
            Some(NoticeAction::RetryCamera(2)),
        );
        q.upsert_at(
            t0,
            "s9",
            NoticeLevel::Error,
            NoticeCode::PipSwitchFailed,
            None,
            None,
            false,
            9,
            None,
        );

        assert_eq!(q.dismiss_session(7), 2);
        assert!(q.get_key("s7-a").is_none() && q.get_key("s7-b").is_none());
        assert!(q.get_key("s9").is_some(), "other session survives");
        assert!(
            q.get_key("prefs-save").is_some(),
            "session_gen=0 prefs warning survives"
        );
        assert!(q.get_key("other-global").is_some());

        // Explicit gen=0 must be a no-op (never wipes global items).
        assert_eq!(q.dismiss_session(0), 0);
        assert_eq!(q.len(), 3);
    }

    #[test]
    fn push_generates_unique_keys_and_toggle_expanded_is_pure_data() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        let a = q.push_default_ttl(
            t0,
            NoticeLevel::Info,
            NoticeCode::ClipboardDownloadDone,
            None,
            1,
            Some(NoticeAction::OpenClipboardCard),
        );
        let b = q.push_default_ttl(
            t0,
            NoticeLevel::Info,
            NoticeCode::ClipboardDownloadDone,
            None,
            1,
            Some(NoticeAction::OpenClipboardCard),
        );
        assert_ne!(a, b, "push creates fresh entries, not dedup");
        assert_eq!(q.len(), 2);
        let na = q.get(a).unwrap();
        assert_eq!(na.ttl, Some(Duration::from_secs(5)));
        assert_eq!(na.key, format!("event-{a}"));
        assert!(!na.expanded);
        assert!(q.toggle_expanded(a));
        assert!(q.get(a).unwrap().expanded);
        assert!(!q.get(b).unwrap().expanded);
        assert!(!q.toggle_expanded(a));
        assert!(!q.toggle_expanded(999_999), "missing id returns false");
    }

    #[test]
    fn visible_items_newest_first_with_deterministic_tiebreak_and_items_slice() {
        let mut q = NoticeQueue::new();
        let t0 = at(Instant::now(), 0);
        q.upsert_at(
            t0,
            "a",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            None,
            false,
            0,
            None,
        );
        q.upsert_at(
            at(t0, 2),
            "b",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            None,
            false,
            0,
            None,
        );
        q.upsert_at(
            at(t0, 1),
            "c",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            None,
            false,
            0,
            None,
        );
        // Update b at same created time (same code/level keeps created=t0+2).
        let b_id = q.get_key("b").unwrap().id;
        q.upsert_at(
            at(t0, 5),
            "b",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            Some("x".into()),
            None,
            false,
            0,
            None,
        );

        let vis = q.visible_items();
        assert_eq!(vis.len(), 3);
        assert_eq!(vis[0].key, "b");
        assert_eq!(vis[1].key, "c");
        assert_eq!(vis[2].key, "a");
        assert_eq!(q.items().len(), 3);
        assert!(q.get(b_id).is_some());
        assert!(q.get_key("missing").is_none());

        // Same `created` timestamp tie breaks by newer id first.
        let mut q2 = NoticeQueue::new();
        q2.upsert_at(
            t0,
            "first",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            None,
            false,
            0,
            None,
        );
        q2.upsert_at(
            t0,
            "second",
            NoticeLevel::Info,
            NoticeCode::ConnectionNotice,
            None,
            None,
            false,
            0,
            None,
        );
        let vis2 = q2.visible_items();
        assert_eq!(vis2[0].key, "second");
        assert_eq!(vis2[1].key, "first");
    }

    #[test]
    fn clipboard_card_blocks_input_and_back_rules() {
        assert!(clipboard_overlay_blocks_input(
            ClipboardCardMode::Expanded,
            true
        ));
        assert!(!clipboard_overlay_blocks_input(
            ClipboardCardMode::Expanded,
            false
        ));
        assert!(!clipboard_overlay_blocks_input(
            ClipboardCardMode::Capsule,
            true
        ));
        assert!(!clipboard_overlay_blocks_input(
            ClipboardCardMode::Capsule,
            false
        ));

        assert_eq!(
            clipboard_back_step(ClipboardCardMode::Expanded),
            ClipboardBackStep::CollapseToCapsule
        );
        assert_eq!(
            clipboard_back_step(ClipboardCardMode::Capsule),
            ClipboardBackStep::PassThrough
        );
    }

    #[test]
    fn notice_actions_carry_payloads_without_text_parsing() {
        let mut q = NoticeQueue::new();
        let now = Instant::now();
        q.upsert_at(
            now,
            "s",
            NoticeLevel::Error,
            NoticeCode::ScreenSwitchFailed,
            None,
            None,
            false,
            1,
            Some(NoticeAction::RetryScreen(3)),
        );
        q.upsert_at(
            now,
            "p",
            NoticeLevel::Warning,
            NoticeCode::PipSwitchFailed,
            None,
            None,
            false,
            1,
            Some(NoticeAction::RetryPip(None)),
        );
        q.upsert_at(
            now,
            "cam",
            NoticeLevel::Error,
            NoticeCode::CameraOpenFailed,
            None,
            None,
            false,
            1,
            Some(NoticeAction::RetryCamera(0)),
        );
        q.upsert_at(
            now,
            "f",
            NoticeLevel::Warning,
            NoticeCode::TransferFailedNotice,
            None,
            None,
            false,
            0,
            Some(NoticeAction::OpenTransferList),
        );
        assert_eq!(
            q.get_key("s").unwrap().action,
            Some(NoticeAction::RetryScreen(3))
        );
        assert_eq!(
            q.get_key("p").unwrap().action,
            Some(NoticeAction::RetryPip(None))
        );
        assert_eq!(
            q.get_key("cam").unwrap().action,
            Some(NoticeAction::RetryCamera(0))
        );
        assert_eq!(
            q.get_key("f").unwrap().action,
            Some(NoticeAction::OpenTransferList)
        );
        // Raw error detail stays separate from main notice text.
        assert!(!notice_text(NoticeCode::ScreenSwitchFailed, TextLang::En).contains("raw detail"));
    }
}
