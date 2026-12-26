//! Lazy clipboard relay between two controller sessions on one device.
//! The receiving host installs the offer locally. It never forwards it.
use super::Session;
use super::exchange::FILE_BLOCK;
use super::wire::{self, Body, FileItem, Format, reason};
use anyhow::Result;
use bytes::Bytes;
use farwing_protocol::peer::error_code;
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::sync::Semaphore;

#[cfg(test)]
mod tests;

static READERS: Semaphore = Semaphore::const_new(8);

/// Raw file paths and shell metadata must never become ordinary format data.
pub fn file_format(id: u32, name: &str) -> bool {
    id == 15
        || [
            "FileGroupDescriptorW",
            "FileGroupDescriptor",
            "FileContents",
            "FileName",
            "FileNameW",
            "Shell IDList Array",
            "Preferred DropEffect",
            "DropDescription",
            "Shell Object Offsets",
            "DataObjectAttributes",
            "DataObjectAttributesRequiringElevation",
            "public.file-url",
        ]
        .iter()
        .any(|s| s.eq_ignore_ascii_case(name))
}

/// Data belongs to the original offer, never to the ambient system clipboard.
/// Only `valid` runs on the transport path. Reads run outside the OLE thread.
pub trait RelaySource: Send + Sync + 'static {
    fn valid(&self) -> bool;
    fn data(&self, format: &Format) -> Result<Bytes>;
    fn list(&self) -> Result<Vec<FileItem>>;
    fn read(&self, index: u32, offset: u64, length: usize) -> Result<Vec<u8>>;
}

#[derive(Clone)]
pub struct Relay(Arc<Link>);

struct Link {
    source: Arc<dyn RelaySource>,
    origin: Weak<Session>,
    source_id: u64,
    source_epoch: u64,
    target_id: u64,
    target_epoch: u64,
    offer: u32,
    formats: Vec<Format>,
    files: bool,
    generation: AtomicU64,
    listed: AtomicU64,
}

/// One response may span many frames and outlive a permission or offer change.
/// Queued frames must neither retain the offer nor send multiple refusals.
pub(super) struct Delivery {
    link: Weak<Link>,
    files: Option<u64>,
    request: u32,
    refused: AtomicBool,
}

impl Delivery {
    pub(super) fn allow(&self, target: &Session) -> bool {
        let allowed = self.link.upgrade().is_some_and(|link| {
            link.target_id == target.id()
                && target.can_relay(link.target_epoch)
                && link.origin.upgrade().is_some_and(|origin| {
                    origin.can_relay(link.source_epoch)
                        && self.files.is_none_or(|generation| {
                            origin.file_allowed()
                                && target.file_allowed()
                                && link.generation.load(Ordering::Acquire) == generation
                        })
                })
                && link.source.valid()
        });
        if !allowed && self.request != 0 && !self.refused.swap(true, Ordering::AcqRel) {
            target.refuse(self.request, error_code::UNAVAILABLE, reason::PAUSED);
        }
        allowed
    }
}

impl Relay {
    /// Only call for an automatic inbound offer, after applying the native format filter.
    pub fn publish(
        source_session: &Arc<Session>,
        source_epoch: u64,
        source: Arc<dyn RelaySource>,
        mut formats: Vec<Format>,
        target: &Arc<Session>,
    ) -> Result<Option<Self>> {
        let epoch = target.epoch();
        if source_session.id() == target.id()
            || !source_session.can_relay(source_epoch)
            || !target.can_relay(epoch)
            || !source.valid()
        {
            return Ok(None);
        }
        let files = source_session.file_allowed()
            && target.file_allowed()
            && formats.iter().any(|f| f.name == "FileGroupDescriptorW");
        formats.retain(|format| {
            !file_format(format.id, &format.name)
                || (files
                    && matches!(
                        format.name.as_str(),
                        "FileGroupDescriptorW" | "FileContents"
                    ))
        });
        if formats.is_empty() {
            return Ok(None);
        }
        let offer = target.next_offer();
        let frame = wire::push(Body::Offer(wire::Offer {
            offer,
            formats: formats.clone(),
        }));
        let relay = Self(Arc::new(Link {
            source,
            origin: Arc::downgrade(source_session),
            source_id: source_session.id(),
            source_epoch,
            target_id: target.id(),
            target_epoch: epoch,
            offer,
            formats,
            files,
            generation: AtomicU64::new(1),
            listed: AtomicU64::new(0),
        }));
        target.emit_with(epoch, vec![frame], Some(relay.delivery(0, None)))?;
        Ok(Some(relay))
    }

    pub fn offer(&self) -> u32 {
        self.0.offer
    }

    pub fn from_session(&self, id: u64) -> bool {
        self.0.source_id == id
    }

    /// Release only this target's file-list lease. An image is still pasteable.
    pub fn release(&self) {
        self.0.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn delivery(&self, request: u32, files: Option<u64>) -> Arc<Delivery> {
        Arc::new(Delivery {
            link: Arc::downgrade(&self.0),
            request,
            files,
            refused: AtomicBool::new(false),
        })
    }

    /// The backend routes requests for the currently published offer here.
    pub fn serve(&self, target: &Arc<Session>, epoch: u64, id: u32, body: Body) -> Result<()> {
        let link = &self.0;
        if target.id() != link.target_id || epoch != link.target_epoch {
            target.refuse(id, error_code::UNAVAILABLE, reason::PAUSED);
            return Ok(());
        }
        let generation = link.generation.load(Ordering::Acquire);
        let files = match &body {
            Body::Fetch(fetch)
                if fetch.offer == link.offer
                    && fetch.format.as_ref().is_some_and(|format| {
                        !file_format(format.id, &format.name) && link.formats.contains(format)
                    }) =>
            {
                None
            }
            Body::ListFiles(list) if list.offer == link.offer && link.files => Some(generation),
            Body::ReadFile(read)
                if read.offer == link.offer
                    && link.files
                    && read.length as usize <= FILE_BLOCK
                    && link.listed.load(Ordering::Acquire) == generation =>
            {
                Some(generation)
            }
            _ => {
                target.refuse(id, error_code::NOT_FOUND, reason::FORMAT_UNAVAILABLE);
                return Ok(());
            }
        };
        let Ok(slot) = READERS.try_acquire() else {
            target.refuse(id, error_code::BUSY, reason::UNAVAILABLE);
            return Ok(());
        };
        let delivery = self.delivery(id, files);
        let source = link.source.clone();
        let receiver = Arc::downgrade(target);
        std::thread::Builder::new()
            .name("clipboard-relay".into())
            .spawn(move || {
                let _slot = slot;
                if !receiver
                    .upgrade()
                    .is_some_and(|target| delivery.allow(&target))
                {
                    return;
                }
                let reply = match body {
                    Body::Fetch(fetch) => source
                        .data(fetch.format.as_ref().expect("matched format"))
                        .map(|bytes| Reply::Data(fetch.stream, bytes)),
                    Body::ListFiles(_) => source.list().map(Reply::Files),
                    Body::ReadFile(read) => source
                        .read(read.index, read.offset, read.length as usize)
                        .map(|bytes| Reply::Data(read.stream, bytes.into())),
                    _ => unreachable!(),
                };
                let Some(target) = receiver.upgrade().filter(|target| delivery.allow(target))
                else {
                    return;
                };
                let sent = reply.and_then(|reply| match reply {
                    Reply::Data(stream, bytes) => {
                        target.respond_data_with(epoch, id, stream, bytes, Some(delivery))
                    }
                    Reply::Files(items) => {
                        if let Some(link) = delivery.link.upgrade() {
                            link.listed.store(generation, Ordering::Release);
                        }
                        let frames = wire::response(id, Body::Files(wire::Files { items }));
                        target.emit_with(epoch, frames, Some(delivery))
                    }
                });
                if let Err(error) = sent {
                    tracing::debug!(%error, "clipboard relay request failed");
                    let reason = if files.is_some() {
                        reason::FILES_UNAVAILABLE
                    } else {
                        reason::FORMAT_UNAVAILABLE
                    };
                    target.refuse(id, error_code::UNAVAILABLE, reason);
                }
            })?;
        Ok(())
    }
}

enum Reply {
    Data(u32, Bytes),
    Files(Vec<FileItem>),
}
