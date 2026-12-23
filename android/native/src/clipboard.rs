//! The phone's clipboard for the shared clipboard exchange: text, images, and files.
//!
//! `farwing_client_core::features::clipboard` owns the exchange: offers,
//! fetches, streams and the epoch/policy state machine. This module is its
//! `Backend` on Android: it watches the system clipboard while the exchange
//! runs, offers text as CF_UNICODETEXT, images as PNG + CF_DIB, and shared
//! file Uris as a `FileGroupDescriptorW` list, writes host offers into the
//! system clipboard, and answers the peer's requests from local data.

use crate::{clipboard_android, clipboard_formats, intent};
use anyhow::Result;
use farwing_client_core::features::clipboard::{
    Backend, Clipboard as Exchange, Session,
    exchange::{FILE_BLOCK, safe_name},
    wire::{self, Body, FileItem, Format},
};
use farwing_client_core::features::stream_control::controller::handle::endpoints::Clipboard as ClipboardEndpoint;
use farwing_protocol::peer::error_code;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the phone's clipboard is read while a session runs.
const POLL: Duration = Duration::from_millis(400);
/// Grace between a submitted offer and the Ctrl+V that pastes it: the host
/// installs the offer on a different channel from INPUT. Single source of
/// truth shared with the keyboard send FIFO.
pub(crate) const PASTE_DELAY: Duration = Duration::from_millis(150);
/// Largest local image side offered from a gallery copy.
const MAX_LOCAL_IMAGE_SIDE: u32 = 8_192;
/// Largest compressed image read from a local content Uri.
const MAX_LOCAL_IMAGE_INPUT: u64 = 32 * 1024 * 1024;
/// Largest single local file Uri cached for sharing.
const MAX_LOCAL_FILE_BYTES: u64 = 1024 * 1024 * 1024;
/// Largest number of file Uris shared from one copy.
const MAX_LOCAL_FILES: usize = 64;

static CACHE_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn encode_text(text: &str) -> Vec<u8> {
    text.replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The inverse of [`encode_text`], as plain text for Android's clipboard.
pub(crate) fn decode_text(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    if units.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&units).replace("\r\n", "\n"))
}

struct OfferedFile {
    item: FileItem,
    /// Local backing file; `None` for directories or unavailable entries.
    backing: Option<PathBuf>,
}

struct Offered {
    offer: u32,
    text: Option<Vec<u8>>,
    png: Option<Vec<u8>>,
    dib: Option<Vec<u8>>,
    files: Option<Vec<OfferedFile>>,
    cache_dir: Option<PathBuf>,
}

fn cleanup_cache(dir: Option<&Path>, keep: Option<&Path>) {
    if let Some(dir) = dir {
        if Some(dir) != keep {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn store_offered(slot: &Mutex<Option<Arc<Offered>>>, next: Offered) {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = guard.take() {
        cleanup_cache(prev.cache_dir.as_deref(), next.cache_dir.as_deref());
    }
    *guard = Some(Arc::new(next));
}

fn clear_offered(slot: &Mutex<Option<Arc<Offered>>>) {
    let prev = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(prev) = prev {
        cleanup_cache(prev.cache_dir.as_deref(), None);
    }
}

struct PastePending {
    offer: u32,
    due: Instant,
}

/// One pending file offer from the peer, shown in the UI until downloaded.
#[derive(Clone, Debug)]
pub struct ClipboardFilesOffer {
    pub offer: u32,
    pub items: Vec<FileItem>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipboardDownloadOutcome {
    #[default]
    None,
    Active,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardDownloadProgress {
    pub active: bool,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_files: usize,
    pub total_files: usize,
    pub message: String,
    pub outcome: ClipboardDownloadOutcome,
}

struct Shared {
    /// The exchange whose session is active.
    session: Mutex<Option<Weak<Session>>>,
    /// Text put on the system clipboard from the host: seeing it there again
    /// must not offer it back.
    installed: Mutex<Option<String>>,
    /// The last text read from the system clipboard.
    seen: Mutex<Option<String>>,
    /// The last non-text (or unified) local clipboard fingerprint offered/skipped.
    seen_local_sig: Mutex<Option<String>>,
    /// Primary content Uri written to the system clipboard by us.
    last_self_uri: Mutex<Option<String>>,
    /// The local offer we announced, with the data a fetch gets.
    offered: Mutex<Option<Arc<Offered>>>,
    /// Keyboard FIFO paste offer, kept separate from `offered` so the 0.4s
    /// local clipboard watcher cannot overwrite it before the host fetches.
    paste_offered: Mutex<Option<Arc<Offered>>>,
    /// A submitted keyboard paste waiting for its Ctrl+V window.
    paste_at: Mutex<Option<PastePending>>,
    /// When the host successfully fetched the current keyboard paste offer.
    paste_fetched: Mutex<Option<(u32, Instant)>>,
    /// Total keyboard paste offers submitted (diagnostics and tests).
    paste_offers_sent: AtomicU64,
    sync_pref: AtomicBool,
    files_pref: AtomicBool,
    pending_files: Mutex<Option<ClipboardFilesOffer>>,
    download_progress: Mutex<ClipboardDownloadProgress>,
    download_cancel: AtomicBool,
}

/// The Android clipboard device of the shared controller.
#[derive(Clone)]
pub struct Clipboard {
    exchange: Exchange,
    shared: Arc<Shared>,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard {
    pub fn new() -> Self {
        Self::with_options(true, true)
    }

    /// Create the clipboard device with initial automatic-sync and file-sharing switches.
    pub fn with_options(sync: bool, files: bool) -> Self {
        let shared = Arc::new(Shared {
            session: Mutex::new(None),
            installed: Mutex::new(None),
            seen: Mutex::new(None),
            seen_local_sig: Mutex::new(None),
            last_self_uri: Mutex::new(None),
            offered: Mutex::new(None),
            paste_offered: Mutex::new(None),
            paste_at: Mutex::new(None),
            paste_fetched: Mutex::new(None),
            paste_offers_sent: AtomicU64::new(0),
            sync_pref: AtomicBool::new(sync),
            files_pref: AtomicBool::new(files),
            pending_files: Mutex::new(None),
            download_progress: Mutex::new(ClipboardDownloadProgress::default()),
            download_cancel: AtomicBool::new(false),
        });
        let exchange = Exchange::new(
            Android {
                shared: shared.clone(),
            },
            farwing_client_core::transport::transfer::kind::CLIPBOARD,
            None,
        );
        let _ = exchange.set_enabled(sync);
        exchange.set_files(files);
        let weak = Arc::downgrade(&shared);
        if let Err(error) = std::thread::Builder::new()
            .name("yonder-clipboard".to_owned())
            .spawn(move || watch(weak))
        {
            log::warn!("clipboard watcher thread unavailable: {error}");
        }
        Self { exchange, shared }
    }

    /// Whether the exchange runs and may sync automatically: the viewer holds
    /// control and the host negotiated the clipboard feature.
    pub fn can_paste(&self) -> bool {
        let snapshot = self.exchange.snapshot();
        snapshot.active && snapshot.auto
    }

    /// Offer `text` to the host (legacy immediate path); keyboard send FIFO
    /// uses [`Self::submit_paste_at`] with its own clock.
    #[allow(dead_code)]
    pub fn submit(&self, text: &str) -> Result<(), &'static str> {
        self.submit_paste_at(text, Instant::now()).map(|_| ())
    }

    /// Submit a keyboard paste offer at caller-supplied clock `now` and arm the
    /// Ctrl+V window at `now + PASTE_DELAY`. Returns the offer id; stores the
    /// bytes in a dedicated slot that local clipboard watching never replaces.
    pub fn submit_paste_at(&self, text: &str, now: Instant) -> Result<u32, &'static str> {
        if text.is_empty() || text.contains('\0') {
            return Err("文本为空或包含无效字符");
        }
        let bytes = encode_text(text);
        let epoch = self.exchange.epoch();
        let offer = self
            .exchange
            .session()
            .offer(epoch, vec![clipboard_formats::text_format()])
            .map_err(|_| "会话已断开，文字没有发送")?;
        store_offered(
            &self.shared.paste_offered,
            Offered {
                offer,
                text: Some(bytes),
                png: None,
                dib: None,
                files: None,
                cache_dir: None,
            },
        );
        if let Ok(mut fetched) = self.shared.paste_fetched.lock() {
            *fetched = None;
        }
        if let Ok(mut due) = self.shared.paste_at.lock() {
            *due = Some(PastePending {
                offer,
                due: now + PASTE_DELAY,
            });
        }
        self.shared
            .paste_offers_sent
            .fetch_add(1, Ordering::Relaxed);
        Ok(offer)
    }

    /// Whether Ctrl+V for `offer` is due at `now`. Read-only peek: the send
    /// queue owns the once-only phase transition, so a failed key attempt can
    /// retry instead of losing the paste.
    pub fn paste_due_at(&self, offer: u32, now: Instant) -> bool {
        self.shared
            .paste_at
            .lock()
            .ok()
            .and_then(|due| due.as_ref().map(|p| (p.offer, p.due)))
            .is_some_and(|(o, at)| o == offer && now >= at)
    }

    /// Cancel any pending Ctrl+V window without touching `offered` data a
    /// late host fetch might still read.
    pub fn cancel_paste(&self) {
        if let Ok(mut due) = self.shared.paste_at.lock() {
            *due = None;
        }
    }

    /// Instant when the host's fetch of `offer` was successfully answered
    /// (remote pull confirmation, observed at `respond_data`).
    #[allow(dead_code)]
    pub fn paste_fetched_at(&self, offer: u32) -> Option<Instant> {
        self.shared.paste_fetched.lock().ok().and_then(|fetched| {
            fetched
                .as_ref()
                .and_then(|(o, at)| (*o == offer).then_some(*at))
        })
    }

    #[cfg(test)]
    pub(crate) fn paste_offers_sent(&self) -> u64 {
        self.shared.paste_offers_sent.load(Ordering::Relaxed)
    }

    pub fn set_sync_enabled(&self, enabled: bool) {
        self.shared.sync_pref.store(enabled, Ordering::Release);
        let _ = self.exchange.set_enabled(enabled);
    }

    pub fn set_files_enabled(&self, enabled: bool) {
        self.shared.files_pref.store(enabled, Ordering::Release);
        self.exchange.set_files(enabled);
    }

    pub fn sync_enabled(&self) -> bool {
        self.exchange.snapshot().enabled
    }

    pub fn files_enabled(&self) -> bool {
        self.exchange.snapshot().files
    }

    pub fn clipboard_error(&self) -> Option<String> {
        self.exchange.snapshot().error
    }

    pub fn pull_remote(&self) -> Result<usize, String> {
        self.exchange.pull().map_err(|e| format!("{e:#}"))
    }

    pub fn files_offer(&self) -> Option<ClipboardFilesOffer> {
        self.shared
            .pending_files
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    pub fn dismiss_files_offer(&self, offer: u32) {
        let removed = self
            .shared
            .pending_files
            .lock()
            .ok()
            .is_some_and(|mut slot| {
                if slot
                    .as_ref()
                    .is_some_and(|offer_info| offer_info.offer == offer)
                {
                    *slot = None;
                    true
                } else {
                    false
                }
            });
        if removed {
            self.exchange.session().release(offer);
        }
    }

    pub fn download_progress(&self) -> ClipboardDownloadProgress {
        self.shared
            .download_progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_default()
    }

    /// Cancel an in-flight clipboard file download without affecting clipboard sync.
    /// The worker notices the flag between blocks, cleans `.part` files and releases
    /// the remote offer stream once; outcome is `Cancelled` (never reported as failure).
    pub fn cancel_download(&self) {
        self.shared.download_cancel.store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn test_download_cancel_requested(&self) -> bool {
        self.shared.download_cancel.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn test_seed_offer_and_download(
        &self,
        offer: Option<u32>,
        progress: ClipboardDownloadProgress,
    ) {
        if let Ok(mut slot) = self.shared.pending_files.lock() {
            *slot = offer.map(|offer| ClipboardFilesOffer {
                offer,
                items: vec![FileItem {
                    path: "sample.bin".to_owned(),
                    attributes: 0x80,
                    mtime: 0,
                    size: 1024,
                }],
            });
        }
        if let Ok(mut dl) = self.shared.download_progress.lock() {
            *dl = progress;
        }
    }

    pub fn download_files_offer(
        &self,
        offer: u32,
        indices: Vec<usize>,
        dest_dir: PathBuf,
    ) -> Result<(), String> {
        {
            let mut progress = self
                .shared
                .download_progress
                .lock()
                .map_err(|_| "下载状态不可用".to_owned())?;
            if progress.active {
                return Err("正在下载剪贴板文件…".to_owned());
            }
            self.shared.download_cancel.store(false, Ordering::Release);
            *progress = ClipboardDownloadProgress {
                active: true,
                message: "正在准备下载…".to_owned(),
                outcome: ClipboardDownloadOutcome::Active,
                ..ClipboardDownloadProgress::default()
            };
        }

        let cached_items = self
            .files_offer()
            .filter(|f| f.offer == offer)
            .map(|f| f.items);
        if let Some(items) = cached_items.as_deref() {
            apply_download_totals(&self.shared, items, &indices, 0);
        }

        let session = self.exchange.session().clone();
        let epoch = self.exchange.epoch();
        let shared = self.shared.clone();
        let spawned = std::thread::Builder::new()
            .name("yonder-clip-download".to_owned())
            .spawn(move || {
                let result = run_download(
                    &session,
                    epoch,
                    offer,
                    indices,
                    dest_dir.clone(),
                    cached_items,
                    &shared,
                );
                let cancelled = shared.download_cancel.load(Ordering::Acquire);
                let outcome = if cancelled {
                    ClipboardDownloadOutcome::Cancelled
                } else if result.is_ok() {
                    ClipboardDownloadOutcome::Done
                } else {
                    ClipboardDownloadOutcome::Failed
                };
                let message = if cancelled {
                    "下载已取消".to_owned()
                } else {
                    match &result {
                        Ok(done) => done.clone(),
                        Err(error) => format!("下载失败：{error}"),
                    }
                };
                if let Ok(mut progress) = shared.download_progress.lock() {
                    progress.active = false;
                    progress.outcome = outcome;
                    progress.message = message;
                }
                if let Ok(mut pending) = shared.pending_files.lock() {
                    if pending.as_ref().is_some_and(|p| p.offer == offer) {
                        *pending = None;
                    }
                }
                session.release(offer);
            });
        if let Err(error) = spawned {
            if let Ok(mut progress) = self.shared.download_progress.lock() {
                progress.active = false;
                progress.outcome = ClipboardDownloadOutcome::Failed;
                progress.message = format!("无法启动下载线程：{error}");
            }
            return Err(format!("无法启动下载线程：{error}"));
        }
        Ok(())
    }
}

impl ClipboardEndpoint for Clipboard {
    fn exchange(&self) -> Option<Exchange> {
        Some(self.exchange.clone())
    }
    fn set_enabled(&self, enabled: bool) -> Result<()> {
        self.shared.sync_pref.store(enabled, Ordering::Release);
        self.exchange.set_enabled(enabled)
    }
    fn set_files(&self, enabled: bool) {
        self.shared.files_pref.store(enabled, Ordering::Release);
        self.exchange.set_files(enabled)
    }
    fn policy(&self, ready: bool, auto: bool, files: bool) {
        self.exchange.policy(ready, auto, files);
    }
    fn suspend(&self) {
        self.exchange.suspend();
    }
    fn protocol_error(&self, error: String) {
        self.exchange.protocol_error(error);
    }
}

fn is_directory(item: &FileItem) -> bool {
    item.attributes & clipboard_formats::FILE_ATTRIBUTE_DIRECTORY != 0
}

fn selected_indices(items: &[FileItem], indices: &[usize]) -> Vec<usize> {
    if indices.is_empty() {
        return (0..items.len()).collect();
    }
    let mut picked: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|&i| i < items.len())
        .collect();
    picked.sort_unstable();
    picked.dedup();
    picked
}

fn apply_download_totals(
    shared: &Shared,
    items: &[FileItem],
    indices: &[usize],
    done_bytes: u64,
) -> Vec<usize> {
    let picked = selected_indices(items, indices);
    let mut total_bytes = 0u64;
    let mut total_files = 0usize;
    for &index in &picked {
        if !is_directory(&items[index]) {
            total_bytes = total_bytes.saturating_add(items[index].size);
            total_files += 1;
        }
    }
    if let Ok(mut progress) = shared.download_progress.lock() {
        progress.total_bytes = total_bytes;
        progress.total_files = total_files;
        progress.done_bytes = done_bytes;
        progress.done_files = 0;
        progress.message = format!("已下载 0/{total_files} 个文件");
    }
    picked
}

fn part_file_path(final_path: &Path) -> PathBuf {
    let mut name = final_path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

fn run_download(
    session: &Arc<Session>,
    epoch: u64,
    offer: u32,
    indices: Vec<usize>,
    dest_dir: PathBuf,
    cached_items: Option<Vec<FileItem>>,
    shared: &Arc<Shared>,
) -> std::result::Result<String, String> {
    let items = match cached_items {
        Some(items) => items,
        None => session
            .descriptors(epoch, offer)
            .map_err(|e| format!("读取文件列表失败：{e:#}"))?,
    };
    if items.is_empty() {
        return Err("远端文件列表为空".to_owned());
    }
    let picked = apply_download_totals(shared, &items, &indices, 0);
    if picked.is_empty() {
        return Err("没有选中的文件".to_owned());
    }
    std::fs::create_dir_all(&dest_dir).map_err(|e| format!("无法创建目标目录：{e}"))?;

    for &index in &picked {
        let item = &items[index];
        if is_directory(item) {
            let dir = clipboard_formats::local_path_for_item(&dest_dir, &item.path)
                .map_err(|e| format!("不安全的目录路径：{e:#}"))?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建子目录：{e}"))?;
        }
    }

    for &index in &picked {
        let item = &items[index];
        if is_directory(item) {
            continue;
        }
        if !session.valid(epoch) || shared.download_cancel.load(Ordering::Acquire) {
            return Err("会话已关闭，下载已中止".to_owned());
        }
        let dest = clipboard_formats::local_path_for_item(&dest_dir, &item.path)
            .map_err(|e| format!("不安全的文件路径：{e:#}"))?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建父目录：{e}"))?;
        }
        let final_path = clipboard_formats::deduplicate_path(&dest);
        let part = part_file_path(&final_path);
        let write_result = (|| -> std::result::Result<u64, String> {
            let mut file = std::fs::File::create(&part)
                .map_err(|e| format!("无法写入文件 {}：{e}", final_path.display()))?;
            let mut offset = 0u64;
            while offset < item.size {
                if !session.valid(epoch) || shared.download_cancel.load(Ordering::Acquire) {
                    return Err("会话已关闭，下载已中止".to_owned());
                }
                let want = (item.size - offset).min(FILE_BLOCK as u64) as usize;
                let data = session
                    .read_file(epoch, offer, index as u32, offset, want)
                    .map_err(|e| format!("读取 {} 失败：{e:#}", item.path))?;
                if data.is_empty() {
                    break;
                }
                file.write_all(&data)
                    .map_err(|e| format!("写入 {} 失败：{e}", final_path.display()))?;
                offset = offset.saturating_add(data.len() as u64);
                if let Ok(mut progress) = shared.download_progress.lock() {
                    progress.done_bytes = progress.done_bytes.saturating_add(data.len() as u64);
                }
            }
            file.flush()
                .map_err(|e| format!("保存 {} 失败：{e}", final_path.display()))?;
            drop(file);
            Ok(offset)
        })();
        let written = match write_result {
            Ok(n) => n,
            Err(error) => {
                let _ = std::fs::remove_file(&part);
                return Err(error);
            }
        };
        if written < item.size {
            let _ = std::fs::remove_file(&part);
            return Err(format!("文件 {} 内容不完整", item.path));
        }
        if final_path.exists() {
            let _ = std::fs::remove_file(&final_path);
        }
        std::fs::rename(&part, &final_path).map_err(|e| format!("重命名临时文件失败：{e}"))?;
        if let Ok(mut progress) = shared.download_progress.lock() {
            progress.done_files += 1;
            progress.message = format!(
                "已下载 {}/{} 个文件",
                progress.done_files, progress.total_files
            );
        }
    }

    Ok(format!("剪贴板文件已下载到 {}", dest_dir.display()))
}

/// The Android clipboard device: watch the phone's clipboard, install host
/// offers, answer fetches from the last local offer.
struct Android {
    shared: Arc<Shared>,
}

/// Bytes for a keyboard paste offer id, looked up in the dedicated paste slot
/// (never the watcher-shared `offered` slot).
fn paste_text_for_offer(shared: &Shared, offer: u32) -> Option<Vec<u8>> {
    shared
        .paste_offered
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .filter(|o| o.offer == offer)
        .and_then(|o| o.text.clone())
}

impl Android {
    fn cancel_shared_paste(&self) {
        if let Ok(mut due) = self.shared.paste_at.lock() {
            *due = None;
        }
        if let Ok(mut fetched) = self.shared.paste_fetched.lock() {
            *fetched = None;
        }
    }
}

impl Backend for Android {
    fn activate(&self, session: &Arc<Session>) -> Result<()> {
        if let Ok(mut slot) = self.shared.session.lock() {
            *slot = Some(Arc::downgrade(session));
        }
        if let Ok(mut seen) = self.shared.seen.lock() {
            *seen = None;
        }
        if let Ok(mut sig) = self.shared.seen_local_sig.lock() {
            *sig = None;
        }
        if let Ok(mut pending) = self.shared.pending_files.lock() {
            *pending = None;
        }
        clear_offered(&self.shared.offered);
        clear_offered(&self.shared.paste_offered);
        self.cancel_shared_paste();
        Ok(())
    }

    fn remove(&self, _id: u64) {
        if let Ok(mut slot) = self.shared.session.lock() {
            *slot = None;
        }
        if let Ok(mut pending) = self.shared.pending_files.lock() {
            *pending = None;
        }
        self.cancel_shared_paste();
    }

    fn offer(
        &self,
        session: &Arc<Session>,
        epoch: u64,
        offer: u32,
        formats: Vec<Format>,
        pulled: bool,
    ) -> Result<()> {
        if let Some(format) = formats
            .iter()
            .find(|format| clipboard_formats::is_text_format(format))
            .cloned()
        {
            let session = session.clone();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("yonder-clipboard-offer".to_owned())
                .spawn(move || {
                    let result = (|| -> Result<()> {
                        let data = session.data(epoch, offer, &format)?;
                        let Some(text) = decode_text(&data) else {
                            return Ok(());
                        };
                        if !session.valid(epoch) || !(pulled || session.auto()) {
                            return Ok(());
                        }
                        if let Ok(mut installed) = shared.installed.lock() {
                            *installed = Some(text.clone());
                        }
                        if let Ok(mut seen) = shared.seen.lock() {
                            *seen = Some(text.clone());
                        }
                        if let Ok(mut last_uri) = shared.last_self_uri.lock() {
                            *last_uri = None;
                        }
                        if !intent::set_clipboard_text(&text) {
                            log::warn!("clipboard text could not be put on the system clipboard");
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        log::debug!("clipboard offer not installed: {error:#}");
                    }
                });
            if let Err(error) = spawned {
                log::warn!("clipboard offer thread unavailable: {error}");
            }
            return Ok(());
        }

        if let Some(format) = clipboard_formats::preferred_image_format(&formats) {
            let session = session.clone();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("yonder-clipboard-image".to_owned())
                .spawn(move || {
                    let result = (|| -> Result<()> {
                        if !pulled && !session.auto() {
                            return Ok(());
                        }
                        let data = session.data(epoch, offer, &format)?;
                        let (width, height, rgba) =
                            clipboard_formats::decode_image(&data, &format)?;
                        if !session.valid(epoch) || !(pulled || session.auto()) {
                            return Ok(());
                        }
                        let png = clipboard_formats::encode_png(&rgba, width, height)?;
                        if !session.valid(epoch) {
                            return Ok(());
                        }
                        match clipboard_android::set_clipboard_image_png(&png, "clipboard.png") {
                            Ok(uri) if !uri.is_empty() => {
                                if let Ok(mut last_uri) = shared.last_self_uri.lock() {
                                    *last_uri = Some(uri);
                                }
                            }
                            Ok(_) => {}
                            Err(error) => {
                                log::warn!("clipboard image could not be installed: {error:#}")
                            }
                        }
                        Ok(())
                    })();
                    if let Err(error) = result {
                        log::debug!("clipboard image offer not installed: {error:#}");
                    }
                });
            if let Err(error) = spawned {
                log::warn!("clipboard image offer thread unavailable: {error}");
            }
            return Ok(());
        }

        if formats.iter().any(clipboard_formats::is_file_list_format) {
            let files_pref = self.shared.files_pref.load(Ordering::Acquire);
            if !(files_pref || pulled) || !session.file_allowed() {
                return Ok(());
            }
            let session = session.clone();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("yonder-clipboard-files".to_owned())
                .spawn(move || {
                    if !session.valid(epoch) {
                        return;
                    }
                    match session.descriptors(epoch, offer) {
                        Ok(items) => {
                            if !session.valid(epoch) {
                                return;
                            }
                            if let Ok(mut pending) = shared.pending_files.lock() {
                                *pending = Some(ClipboardFilesOffer { offer, items });
                            }
                        }
                        Err(error) => {
                            log::warn!("clipboard file descriptors unavailable: {error:#}")
                        }
                    }
                });
            if let Err(error) = spawned {
                log::warn!("clipboard files thread unavailable: {error}");
            }
            return Ok(());
        }

        Ok(())
    }

    fn request(&self, session: &Arc<Session>, epoch: u64, id: u32, body: Body) -> Result<()> {
        if let Body::Fetch(fetch) = body {
            // Dedicated keyboard paste slot is checked first and never
            // overwritten by local clipboard watch offers.
            if fetch
                .format
                .as_ref()
                .is_some_and(clipboard_formats::is_text_format)
                && let Some(bytes) = paste_text_for_offer(&self.shared, fetch.offer)
            {
                session.respond_data(epoch, id, fetch.stream, bytes)?;
                if let Ok(mut fetched) = self.shared.paste_fetched.lock() {
                    *fetched = Some((fetch.offer, Instant::now()));
                }
                return Ok(());
            }
            let offered = self
                .shared
                .offered
                .lock()
                .ok()
                .and_then(|slot| slot.clone());
            let bytes = offered.as_ref().and_then(|offered| {
                if offered.offer != fetch.offer {
                    return None;
                }
                let fmt = fetch.format.as_ref()?;
                if clipboard_formats::is_text_format(fmt) {
                    offered.text.clone()
                } else if fmt.name.eq_ignore_ascii_case("PNG") {
                    offered.png.clone()
                } else if clipboard_formats::is_image_format(fmt) {
                    offered.dib.clone()
                } else {
                    None
                }
            });
            if let Some(bytes) = bytes {
                session.respond_data(epoch, id, fetch.stream, bytes)?;
                return Ok(());
            }
            session.refuse(id, error_code::NOT_FOUND, wire::reason::FORMAT_UNAVAILABLE);
            return Ok(());
        }

        if let Body::ListFiles(list) = body {
            let thread_session = session.clone();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("yonder-clip-listfiles".to_owned())
                .spawn(move || {
                    let items = shared.offered.lock().ok().and_then(|slot| {
                        slot.as_ref()
                            .filter(|o| o.offer == list.offer)
                            .and_then(|o| o.files.as_ref())
                            .map(|files| files.iter().map(|f| f.item.clone()).collect::<Vec<_>>())
                    });
                    match items.filter(|items| !items.is_empty()) {
                        Some(items) => {
                            if let Err(error) = thread_session.respond(
                                epoch,
                                id,
                                Body::Files(wire::Files { items }),
                            ) {
                                log::debug!("clipboard ListFiles respond failed: {error:#}");
                            }
                        }
                        None => thread_session.refuse(
                            id,
                            error_code::NOT_FOUND,
                            wire::reason::FILES_UNAVAILABLE,
                        ),
                    }
                });
            if spawned.is_err() {
                session.refuse(id, error_code::NOT_FOUND, wire::reason::FILES_UNAVAILABLE);
            }
            return Ok(());
        }

        if let Body::ReadFile(read) = body {
            let thread_session = session.clone();
            let shared = self.shared.clone();
            let spawned = std::thread::Builder::new()
                .name("yonder-clip-readfile".to_owned())
                .spawn(move || {
                    let data = read_backing_slice(&shared, &read);
                    match data {
                        Ok(data) => {
                            if let Err(error) =
                                thread_session.respond_data(epoch, id, read.stream, data)
                            {
                                log::debug!("clipboard ReadFile respond failed: {error:#}");
                            }
                        }
                        Err(()) => thread_session.refuse(
                            id,
                            error_code::NOT_FOUND,
                            wire::reason::FILES_UNAVAILABLE,
                        ),
                    }
                });
            if spawned.is_err() {
                session.refuse(id, error_code::NOT_FOUND, wire::reason::FILES_UNAVAILABLE);
            }
            return Ok(());
        }

        session.refuse(id, error_code::NOT_FOUND, wire::reason::FORMAT_UNAVAILABLE);
        Ok(())
    }

    fn release(&self, _id: u64, offer: u32) -> Result<()> {
        let prev = self.shared.offered.lock().ok().and_then(|mut slot| {
            if slot
                .as_ref()
                .is_some_and(|o| o.offer == offer && o.files.is_some())
            {
                slot.take()
            } else {
                None
            }
        });
        if let Some(prev) = prev {
            cleanup_cache(prev.cache_dir.as_deref(), None);
        }
        Ok(())
    }
}

fn read_backing_slice(shared: &Shared, read: &wire::ReadFile) -> std::result::Result<Vec<u8>, ()> {
    if read.length == 0 || (read.length as usize) > FILE_BLOCK {
        return Err(());
    }
    let guard = shared.offered.lock().map_err(|_| ())?;
    let offered = guard.as_ref().filter(|o| o.offer == read.offer).ok_or(())?;
    let files = offered.files.as_ref().ok_or(())?;
    let entry = files.get(read.index as usize).ok_or(())?;
    if is_directory(&entry.item) {
        return Err(());
    }
    let backing = entry.backing.as_ref().ok_or(())?;
    let size = std::fs::metadata(backing)
        .map(|m| m.len())
        .unwrap_or(entry.item.size);
    let avail = size.saturating_sub(read.offset).min(read.length as u64) as usize;
    if avail == 0 {
        return Ok(Vec::new());
    }
    let mut file = std::fs::File::open(backing).map_err(|_| ())?;
    file.seek(SeekFrom::Start(read.offset)).map_err(|_| ())?;
    let mut buf = vec![0u8; avail];
    file.read_exact(&mut buf).map_err(|_| ())?;
    Ok(buf)
}

/// Make a single safe filename segment for a shared local file.
fn sanitize_item_name(name: &str) -> String {
    let mut cleaned: String = name
        .chars()
        .map(|c| {
            if c < ' '
                || matches!(
                    c,
                    '\0' | ':' | '/' | '\\' | '<' | '>' | '"' | '|' | '?' | '*'
                )
            {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    while cleaned.ends_with('.') || cleaned.ends_with(' ') {
        cleaned.pop();
    }
    let stem_upper = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        cleaned.insert(0, '_');
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || !safe_name(&cleaned) {
        return "file".to_owned();
    }
    cleaned
}

enum LocalContent {
    Empty,
    Text(String),
    Image { uri: String },
    Files(Vec<String>),
}

fn is_image_item(item: &clipboard_android::ClipboardItemInfo) -> bool {
    item.uri.is_some()
        && item
            .mime_type
            .as_deref()
            .is_some_and(|m| m.starts_with("image/"))
}

fn classify_items(items: &[clipboard_android::ClipboardItemInfo]) -> LocalContent {
    if items.is_empty() {
        return LocalContent::Empty;
    }
    for item in items {
        if is_image_item(item) {
            if let Some(uri) = item.uri.clone() {
                let text_is_filename = match item.text.as_deref() {
                    None => true,
                    Some(t) if t.is_empty() => true,
                    Some(t) => {
                        item.display_name.as_deref() == Some(t) || item.uri.as_deref() == Some(t)
                    }
                };
                if text_is_filename {
                    return LocalContent::Image { uri };
                }
            }
        }
    }
    let file_uris: Vec<String> = items
        .iter()
        .filter(|item| {
            item.uri.is_some()
                && !is_image_item(item)
                && item.text.as_deref().is_none_or(str::is_empty)
        })
        .filter_map(|item| item.uri.clone())
        .collect();
    if !file_uris.is_empty() {
        return LocalContent::Files(file_uris);
    }
    if let Some(text) = items
        .iter()
        .find_map(|item| item.text.clone())
        .filter(|t| !t.is_empty())
    {
        return LocalContent::Text(text);
    }
    LocalContent::Empty
}

fn content_key(content: &LocalContent) -> String {
    match content {
        LocalContent::Empty => "E:".to_owned(),
        LocalContent::Text(t) => format!("T:{t}"),
        LocalContent::Image { uri } => format!("I:{uri}"),
        LocalContent::Files(uris) => format!("F:{}", uris.join("\n")),
    }
}

/// Watch the phone's clipboard while the exchange is alive. Android 10+ lets a
/// foreground app read it; a copy made in another app is picked up when the
/// viewer comes back to the foreground.
fn watch(shared: Weak<Shared>) {
    loop {
        std::thread::sleep(POLL);
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let items = clipboard_android::read_clipboard_items();
        let content = match classify_items(&items) {
            LocalContent::Empty => match intent::clipboard_text() {
                Some(text) if !text.is_empty() => LocalContent::Text(text),
                _ => LocalContent::Empty,
            },
            other => other,
        };

        // Track clipboard changes even while sync/auto is paused so content
        // copied earlier is not offered retroactively.
        let key = content_key(&content);
        {
            let mut sig = shared
                .seen_local_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match sig.as_deref() {
                None => {
                    *sig = Some(key);
                    if let LocalContent::Text(text) = &content {
                        *shared.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
                    }
                    continue;
                }
                Some(current) if current == key.as_str() => {
                    continue;
                }
                Some(_) => *sig = Some(key),
            }
        }

        let Some(session) = shared
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .and_then(|session| session.upgrade())
        else {
            continue;
        };
        let epoch = session.epoch();
        if !session.valid(epoch) || !shared.sync_pref.load(Ordering::Acquire) || !session.auto() {
            continue;
        }

        match content {
            LocalContent::Empty => {}
            LocalContent::Text(text) => {
                *shared.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
                if text.is_empty() {
                    continue;
                }
                {
                    let mut last_uri = shared
                        .last_self_uri
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if last_uri.as_deref() == Some(text.as_str()) {
                        continue;
                    }
                    *last_uri = None;
                }
                if shared
                    .installed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    == Some(text.as_str())
                {
                    continue;
                }
                let bytes = encode_text(&text);
                match session.offer(epoch, vec![clipboard_formats::text_format()]) {
                    Ok(offer) => store_offered(
                        &shared.offered,
                        Offered {
                            offer,
                            text: Some(bytes),
                            png: None,
                            dib: None,
                            files: None,
                            cache_dir: None,
                        },
                    ),
                    Err(error) => log::debug!("clipboard offer not sent: {error:#}"),
                }
            }
            LocalContent::Image { uri } => {
                let is_self = shared
                    .last_self_uri
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    == Some(uri.as_str());
                if is_self {
                    continue;
                }
                if let Err(error) = offer_local_image(&session, epoch, &uri, &shared) {
                    log::debug!("clipboard image not offered: {error:#}");
                }
            }
            LocalContent::Files(uris) => {
                if !shared.files_pref.load(Ordering::Acquire) || !session.file_allowed() {
                    continue;
                }
                let primary_is_self = uris
                    .first()
                    .and_then(|first| {
                        shared
                            .last_self_uri
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .as_deref()
                            .map(|self_uri| self_uri == first)
                    })
                    .unwrap_or(false);
                if primary_is_self {
                    continue;
                }
                if let Err(error) = offer_local_files(&session, epoch, &uris, &items, &shared) {
                    log::debug!("clipboard files not offered: {error:#}");
                }
            }
        }
    }
}

fn offer_local_image(
    session: &Arc<Session>,
    epoch: u64,
    uri: &str,
    shared: &Arc<Shared>,
) -> Result<()> {
    let raw = clipboard_android::read_uri_bytes(uri, MAX_LOCAL_IMAGE_INPUT)?;
    let decoded = image::load_from_memory(&raw)?;
    let width = decoded.width();
    let height = decoded.height();
    anyhow::ensure!(
        (1..=MAX_LOCAL_IMAGE_SIDE).contains(&width) && (1..=MAX_LOCAL_IMAGE_SIDE).contains(&height),
        "clipboard image too large"
    );
    let rgba = decoded.to_rgba8();
    let png = clipboard_formats::encode_png(rgba.as_raw(), width, height)?;
    let dib = clipboard_formats::encode_dib(rgba.as_raw(), width, height)?;
    if !session.valid(epoch) {
        return Ok(());
    }
    let offer = session.offer(epoch, clipboard_formats::image_formats())?;
    store_offered(
        &shared.offered,
        Offered {
            offer,
            text: None,
            png: Some(png),
            dib: Some(dib),
            files: None,
            cache_dir: None,
        },
    );
    Ok(())
}

fn offer_local_files(
    session: &Arc<Session>,
    epoch: u64,
    uris: &[String],
    clipboard_items: &[clipboard_android::ClipboardItemInfo],
    shared: &Arc<Shared>,
) -> Result<()> {
    let seq = CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir()
        .join("yonder-clip-share")
        .join(format!("{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let mut entries = Vec::new();
    for uri in uris.iter().take(MAX_LOCAL_FILES) {
        if !session.valid(epoch) {
            cleanup_cache(Some(&dir), None);
            return Ok(());
        }
        let meta = clipboard_items
            .iter()
            .find(|it| it.uri.as_deref() == Some(uri.as_str()));
        let raw_name = meta
            .and_then(|it| it.display_name.clone())
            .or_else(|| uri.rsplit('/').next().map(str::to_owned))
            .unwrap_or_else(|| "file".to_owned());
        let top_name = sanitize_item_name(&raw_name);
        let candidate = dir.join(&top_name);
        let target = clipboard_formats::deduplicate_path(&candidate);
        let target_name = target
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or(top_name);
        match clipboard_android::read_uri_to_file(uri, &target, MAX_LOCAL_FILE_BYTES) {
            Ok(size) => {
                let mtime_ms = std::fs::metadata(&target)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or_else(|| {
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis() as i64)
                            .unwrap_or(0)
                    });
                entries.push(OfferedFile {
                    item: FileItem {
                        path: target_name,
                        attributes: clipboard_formats::FILE_ATTRIBUTE_NORMAL,
                        mtime: clipboard_formats::filetime_from_unix_ms(mtime_ms),
                        size,
                    },
                    backing: Some(target),
                });
            }
            Err(error) => {
                log::debug!("clipboard file uri not readable: {error:#}");
            }
        }
    }
    if entries.is_empty() {
        cleanup_cache(Some(&dir), None);
        return Ok(());
    }
    if !session.valid(epoch) {
        cleanup_cache(Some(&dir), None);
        return Ok(());
    }
    match session.offer(epoch, clipboard_formats::file_list_formats()) {
        Ok(offer) => {
            store_offered(
                &shared.offered,
                Offered {
                    offer,
                    text: None,
                    png: None,
                    dib: None,
                    files: Some(entries),
                    cache_dir: Some(dir),
                },
            );
        }
        Err(error) => {
            cleanup_cache(Some(&dir), None);
            log::debug!("clipboard file offer not sent: {error:#}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn dismiss_files_offer_clears_only_matching_offer() {
        let cb = Clipboard::with_options(false, true);
        cb.test_seed_offer_and_download(
            Some(41),
            ClipboardDownloadProgress {
                active: false,
                ..Default::default()
            },
        );
        assert_eq!(cb.files_offer().map(|o| o.offer), Some(41));
        cb.dismiss_files_offer(999);
        assert_eq!(cb.files_offer().map(|o| o.offer), Some(41));
        cb.dismiss_files_offer(41);
        assert!(cb.files_offer().is_none());
    }
    use super::*;
    use clipboard_android::ClipboardItemInfo;

    #[test]
    fn unicode_text_is_utf16le_crlf_and_nul_terminated() {
        let bytes = encode_text("a\n中\r\nb");
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(units.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&units[..units.len() - 1]).unwrap(),
            "a\r\n中\r\nb"
        );
        assert_eq!(decode_text(&bytes).as_deref(), Some("a\n中\nb"));
        assert_eq!(decode_text(&[]), None);
    }

    #[test]
    fn sanitize_item_name_produces_safe_names() {
        for raw in [
            "正常文件.txt",
            "a/b\\c:d?.txt",
            "CON",
            "CON.txt",
            "trailing. ",
            "",
            "..",
            ".",
            "<bad>|name*",
            "\u{0007}bell",
        ] {
            let name = sanitize_item_name(raw);
            assert!(safe_name(&name), "{raw} -> {name} not safe");
        }
        assert_eq!(sanitize_item_name("CON"), "_CON");
        assert_eq!(sanitize_item_name("a/b.txt"), "a_b.txt");
        assert_eq!(sanitize_item_name(""), "file");
        let long = "很".repeat(200);
        assert!(safe_name(&sanitize_item_name(&long)));
    }

    #[test]
    fn options_and_toggles_track_exchange_switches() {
        let cb = Clipboard::with_options(false, true);
        assert!(!cb.sync_enabled());
        assert!(cb.files_enabled());
        cb.set_sync_enabled(true);
        assert!(cb.sync_enabled());
        cb.set_files_enabled(false);
        assert!(!cb.files_enabled());
        cb.set_files_enabled(true);
        assert!(cb.files_enabled());
        cb.set_sync_enabled(false);
        assert!(!cb.sync_enabled());
        assert!(cb.files_offer().is_none());
        assert_eq!(cb.download_progress(), ClipboardDownloadProgress::default());
        cb.dismiss_files_offer(42);
        assert!(cb.can_paste() == false);
        assert!(cb.submit("").is_err());
    }

    /// Local clipboard watch overwriting `offered` must never clobber a
    /// keyboard paste's text before the remote host fetches it.
    #[test]
    fn keyboard_paste_offer_survives_local_clipboard_watch_overwrite() {
        use farwing_client_core::features::clipboard::wire::{self, Body, Fetch};
        use farwing_client_core::features::stream_control::controller::handle::endpoints::Clipboard as ClipboardEndpoint;

        let cb = Clipboard::with_options(true, false);
        cb.set_sync_enabled(true);
        let exchange = cb.exchange().expect("exchange endpoint");
        let _sender_task = exchange.sender(|_epoch, _frame| async move { Ok(()) });
        exchange.policy(true, true, false);
        assert!(cb.can_paste());

        let t0 = Instant::now();
        let offer = cb
            .submit_paste_at("你好密码", t0)
            .expect("paste offer submitted");
        assert_eq!(cb.paste_offers_sent(), 1);
        assert!(!cb.paste_due_at(offer, t0 + PASTE_DELAY - Duration::from_millis(1)));
        assert!(cb.paste_due_at(offer, t0 + PASTE_DELAY));
        assert_eq!(cb.paste_fetched_at(offer), None);

        // Watcher announces a different local system clipboard copy, even
        // reusing the same numeric offer slot for hostile worst case.
        store_offered(
            &cb.shared.offered,
            Offered {
                offer: offer.wrapping_add(1),
                text: Some(encode_text("local watch text")),
                png: None,
                dib: None,
                files: None,
                cache_dir: None,
            },
        );
        assert_eq!(
            paste_text_for_offer(&cb.shared, offer).as_deref(),
            Some(encode_text("你好密码").as_slice())
        );

        // Real Fetch request through the exchange protocol -> respond_data OK
        // and confirmation timestamp recorded.
        let frames = wire::request(
            77,
            Body::Fetch(Fetch {
                offer,
                format: Some(clipboard_formats::text_format()),
                stream: 0,
            }),
        );
        for frame in frames {
            cb.exchange
                .receive(&frame)
                .expect("exchange receives fetch request");
        }
        assert!(cb.paste_fetched_at(offer).is_some());

        // Cancel clears the pending window so no later Ctrl+V can fire from it.
        cb.cancel_paste();
        assert!(!cb.paste_due_at(offer, t0 + Duration::from_secs(10)));
    }

    #[test]
    fn classify_items_separates_text_images_and_files() {
        let text_item = ClipboardItemInfo {
            text: Some("你好".into()),
            ..Default::default()
        };
        assert!(matches!(
            classify_items(&[text_item]),
            LocalContent::Text(_)
        ));

        let image_item = ClipboardItemInfo {
            uri: Some("content://media/images/1".into()),
            mime_type: Some("image/png".into()),
            display_name: Some("a.png".into()),
            ..Default::default()
        };
        assert!(matches!(
            classify_items(&[image_item]),
            LocalContent::Image { .. }
        ));

        let file_item = ClipboardItemInfo {
            uri: Some("content://docs/2".into()),
            mime_type: Some("application/pdf".into()),
            display_name: Some("b.pdf".into()),
            ..Default::default()
        };
        assert!(matches!(
            classify_items(&[file_item]),
            LocalContent::Files(_)
        ));
        assert!(matches!(classify_items(&[]), LocalContent::Empty));
    }
}
