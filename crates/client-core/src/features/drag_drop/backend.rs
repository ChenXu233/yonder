//! The desktop operations needed by the shared drag state machine.
use super::wire::DragImage;
use crate::features::clipboard::{Clipboard, MAX_FILES, exchange::safe_name, wire::FileItem};
use crate::i18n::t;
use anyhow::{Result, anyhow, ensure};
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    pub token: u64,
    pub drag: u64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FileSummary {
    pub count: u32,
    pub bytes: u64,
    pub first_name: String,
}

pub struct FileOfferStatus {
    pub bytes_read: u64,
    pub completed: Option<Result<(), String>>,
}

pub enum Event {
    Feedback(u32),
    Released,
    Finished {
        accepted: bool,
        effect: u32,
        error: Option<String>,
    },
}

pub enum PortalEvent<O> {
    Unavailable,
    Captured(Vec<PathBuf>, bool),
    Resumed(O),
    Released,
    Failed(String),
}

pub type Guard = Arc<dyn Fn() -> bool + Send + Sync>;
pub type Notify<E> = Arc<dyn Fn(E) + Send + Sync>;

/// One negotiated drag owns one private DRAG file exchange. Its offer is
/// rendered lazily, independently of the user's system clipboard.
/// Clones should share the dispatcher of the same desktop or window.
pub trait Backend: Clone + Send + Sync + 'static {
    type Files: Clone + Deref<Target = Clipboard> + Send + Sync + 'static;
    type Offer: FileOffer;
    type Session: DragSession;
    type Portal: Portal;
    type Original: OriginalDrag;

    fn desktop_available(&self) -> bool;
    fn left_held(&self) -> bool;
    fn wake_viewer(&self, owner: u64);
    fn isolated_files(&self, guard: Guard) -> (Self::Files, mpsc::Receiver<Self::Offer>);
    fn publish_files(
        &self,
        files: Self::Files,
        paths: Vec<PathBuf>,
    ) -> impl Future<Output = Result<FileSummary>> + Send;
    fn selection(&self, paths: &[PathBuf]) -> Result<DragImage>;

    /// With no remote position the physical pointer drives this drag.
    fn start(
        &self,
        position: Option<Position>,
        offer: Self::Offer,
        identity: Option<Identity>,
        image: Option<DragImage>,
        guard: Guard,
        notify: Notify<Event>,
    ) -> Result<Self::Session>;

    /// Capture an existing source gesture for a reverse drag. Drop ends capture.
    fn portal(
        &self,
        position: Position,
        preserve: bool,
        guard: Guard,
        notify: Notify<PortalEvent<Self::Original>>,
    ) -> Result<Self::Portal>;
}

pub trait FileOffer: Clone + Send + Sync + 'static {
    /// Called on a blocking thread before starting the native operation.
    fn prepare(&self) -> Result<FileSummary>;
    fn dragging(&self, value: bool);
    fn cancel(&self);
    fn status(&self) -> FileOfferStatus;
}

pub trait DragSession: Send + Sync + 'static {
    fn position(&self, point: Position);
    fn commit(&self, point: Position) -> Result<()>;
    fn cancel(&self);
}

pub trait Portal: Send + Sync + 'static {
    fn resume(&self, point: Position);
}

pub trait OriginalDrag: Send + Sync + 'static {
    fn live(&self) -> bool;
    fn cancel(&self) -> Result<()>;
}

pub fn file_summary<'a>(items: impl Iterator<Item = &'a FileItem>) -> Result<FileSummary> {
    let mut summary = FileSummary {
        count: 0,
        bytes: 0,
        first_name: String::new(),
    };
    for item in items {
        if summary.first_name.is_empty() {
            summary.first_name = item.path.clone();
        }
        ensure!(
            safe_name(&item.path),
            "{}",
            t().features.clipboard_unsafe_name
        );
        summary.count += 1;
        summary.bytes = summary
            .bytes
            .checked_add(item.size)
            .ok_or_else(|| anyhow!("{}", t().features.clipboard_total_size_overflow))?;
    }
    ensure!(
        summary.count > 0 && summary.count as usize <= MAX_FILES,
        "{}",
        t().features.clipboard_file_list_size
    );
    Ok(summary)
}
