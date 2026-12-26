//! In-memory contents for CLIPBOARD v2 and DRAG, without accessing the system clipboard.
use super::{
    exchange::FILE_BLOCK,
    transport::{Backend, Clipboard, Session, lock},
    wire::{self, Body, FileItem, Format},
};
use crate::i18n::t;
use anyhow::{Result, anyhow, ensure};
use std::{
    ops::Deref,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Default)]
struct Store {
    local: Mutex<Option<Local>>,
    remote: Mutex<Option<(u32, Vec<Format>)>>,
    offered: Condvar,
}

struct Local {
    offer: u32,
    formats: Vec<Format>,
    contents: Vec<(Format, Vec<u8>)>,
    files: Vec<(FileItem, Vec<u8>)>,
}

/// The formats announcing a file list, as the native adapter offers them.
fn file_formats() -> Vec<Format> {
    ["FileGroupDescriptorW", "FileContents"]
        .into_iter()
        .map(|name| Format {
            id: 0,
            name: name.into(),
        })
        .collect()
}

impl Backend for Arc<Store> {
    fn offer(
        &self,
        _session: &Arc<Session>,
        _epoch: u64,
        offer: u32,
        formats: Vec<Format>,
        _pulled: bool,
    ) -> Result<()> {
        *lock(&self.remote) = Some((offer, formats));
        self.offered.notify_all();
        Ok(())
    }

    fn request(&self, session: &Arc<Session>, epoch: u64, id: u32, body: Body) -> Result<()> {
        use farwing_protocol::peer::error_code;
        let local = lock(&self.local);
        let current = |offer: u32| local.as_ref().filter(|local| local.offer == offer);
        let result = match body {
            Body::Fetch(fetch) => match (current(fetch.offer), fetch.format) {
                (Some(local), Some(format)) => {
                    match local.contents.iter().find(|(f, _)| f == &format) {
                        Some((_, data)) => {
                            session.respond_data(epoch, id, fetch.stream, data.clone())
                        }
                        None => Err(anyhow!("{}", t().features.clipboard_format_not_offered)),
                    }
                }
                _ => Err(anyhow!("{}", t().features.clipboard_offer_expired)),
            },
            Body::ListFiles(list) => match current(list.offer).filter(|l| !l.files.is_empty()) {
                Some(local) => session.respond(
                    epoch,
                    id,
                    Body::Files(wire::Files {
                        items: local.files.iter().map(|(item, _)| item.clone()).collect(),
                    }),
                ),
                None => Err(anyhow!("{}", t().features.clipboard_file_offer_expired)),
            },
            Body::ReadFile(read) => {
                match current(read.offer).and_then(|local| local.files.get(read.index as usize)) {
                    Some((item, data))
                        if item.attributes & 0x10 == 0 && read.length as usize <= FILE_BLOCK =>
                    {
                        let start = (read.offset as usize).min(data.len());
                        let end = (start + read.length as usize).min(data.len());
                        session.respond_data(epoch, id, read.stream, data[start..end].to_vec())
                    }
                    _ => Err(anyhow!("{}", t().features.clipboard_invalid_request)),
                }
            }
            Body::Pull(_) => session.respond(
                epoch,
                id,
                Body::Offer(wire::Offer {
                    offer: local.as_ref().map_or(0, |local| local.offer),
                    formats: local
                        .as_ref()
                        .map(|local| local.formats.clone())
                        .unwrap_or_default(),
                }),
            ),
            _ => Err(anyhow!("{}", t().features.clipboard_invalid_request)),
        };
        if let Err(error) = result {
            tracing::debug!(error = %format!("{error:#}"), "clipboard request refused");
            session.refuse(id, error_code::NOT_FOUND, wire::reason::FILES_UNAVAILABLE);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct MemoryClipboard {
    clipboard: Clipboard,
    store: Arc<Store>,
}

impl Deref for MemoryClipboard {
    type Target = Clipboard;

    fn deref(&self) -> &Clipboard {
        &self.clipboard
    }
}

impl MemoryClipboard {
    pub fn new(kind: i32) -> Self {
        let store = Arc::new(Store::default());
        let clipboard = Clipboard::new(store.clone(), kind, None);
        clipboard
            .set_enabled(true)
            .expect("enable in-memory clipboard");
        clipboard.policy(true, true, true);
        Self { clipboard, store }
    }

    /// Publish in-memory contents: formats with their data and, optionally,
    /// files (`FileItem` + contents; directories have no contents).
    pub fn memory_offer(
        &self,
        contents: Vec<(Format, Vec<u8>)>,
        files: Vec<(FileItem, Vec<u8>)>,
    ) -> Result<u32> {
        let store = &self.store;
        let mut formats: Vec<Format> = contents.iter().map(|(f, _)| f.clone()).collect();
        if !files.is_empty() {
            formats.extend(file_formats());
        }
        let mut local = lock(&store.local);
        let offer = self.session().offer(self.epoch(), formats.clone())?;
        *local = Some(Local {
            offer,
            formats,
            contents,
            files,
        });
        Ok(offer)
    }
    /// Wait for the peer's next offer newer than `after` (0: any).
    pub fn memory_wait_offer(&self, after: u32, timeout: Duration) -> Result<(u32, Vec<Format>)> {
        let store = &self.store;
        let deadline = std::time::Instant::now() + timeout;
        let mut remote = lock(&store.remote);
        loop {
            if let Some((offer, formats)) = remote.as_ref()
                && *offer != after
            {
                return Ok((*offer, formats.clone()));
            }
            let left = deadline
                .checked_duration_since(std::time::Instant::now())
                .ok_or_else(|| anyhow!("{}", t().features.clipboard_remote_timeout))?;
            remote = store
                .offered
                .wait_timeout(remote, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    /// Contents of `format` in the peer's offer `offer` (blocks).
    pub fn memory_fetch(&self, offer: u32, format: &Format) -> Result<Vec<u8>> {
        self.session().data(self.epoch(), offer, format)
    }
    /// The file list of the peer's offer (blocks).
    pub fn memory_list(&self, offer: u32) -> Result<Vec<FileItem>> {
        self.session().descriptors(self.epoch(), offer)
    }
    /// A whole file of the peer's offer, read in protocol blocks (blocks).
    pub fn memory_read(&self, offer: u32, index: u32, size: u64) -> Result<Vec<u8>> {
        let mut data = Vec::with_capacity(size as usize);
        while (data.len() as u64) < size {
            let length = (size - data.len() as u64).min(FILE_BLOCK as u64) as usize;
            let block =
                self.session()
                    .read_file(self.epoch(), offer, index, data.len() as u64, length)?;
            ensure!(
                !block.is_empty(),
                "{}",
                t().features.clipboard_length_mismatch
            );
            data.extend_from_slice(&block);
        }
        Ok(data)
    }
    /// The peer no longer reads the files of its `offer`.
    pub fn memory_release(&self, offer: u32) {
        self.session().release(offer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::peer::{self, FrameType};
    use crate::transport::transfer;
    use prost::Message as _;
    use sha2::Digest;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    /// Two exchanges wired back to back: every frame one sends is received
    /// by the other, as the session and bulk channels would deliver it.
    fn pair(kind: i32) -> (tokio::runtime::Runtime, MemoryClipboard, MemoryClipboard) {
        let runtime = runtime();
        let a = MemoryClipboard::new(kind);
        let b = MemoryClipboard::new(kind);
        for (from, to) in [(a.clone(), b.clone()), (b.clone(), a.clone())] {
            let _guard = runtime.enter();
            runtime.spawn(from.sender(move |_, frame| {
                let to = to.clone();
                async move {
                    assert!(frame.len() <= 64 * 1024, "frame of {} bytes", frame.len());
                    assert!(to.receive(&frame)?, "frame not claimed");
                    Ok(())
                }
            }));
        }
        (runtime, a, b)
    }

    fn blob(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    #[test]
    fn text_rich_formats_and_large_contents_round_trip() {
        let (_runtime, a, b) = pair(transfer::kind::CLIPBOARD);
        let text = Format {
            id: 13,
            name: String::new(),
        };
        let html = Format {
            id: 0xc0b1,
            name: "HTML Format".into(),
        };
        let image = Format {
            id: 8,
            name: String::new(),
        };
        let large = Format {
            id: 0xc0f0,
            name: "Farwing.Test.Blob".into(),
        };
        let contents = vec![
            (
                text.clone(),
                "你好, clipboard\0"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            ),
            (html.clone(), b"Version:1.0\r\n<b>rich</b>".to_vec()),
            (image.clone(), blob(300 * 1024, 1)),
            (large.clone(), blob(24 * 1024 * 1024 + 17, 2)),
        ];
        let offer = a.memory_offer(contents.clone(), Vec::new()).unwrap();
        let (seen, formats) = b.memory_wait_offer(0, Duration::from_secs(5)).unwrap();
        assert_eq!(seen, offer);
        assert_eq!(formats.len(), 4);
        for (format, data) in &contents {
            let got = b.memory_fetch(offer, format).unwrap();
            assert_eq!(got.len(), data.len());
            assert!(got == *data, "format {} differs", format.id);
        }
        // An outdated offer or an unknown format fails without hanging.
        assert!(b.memory_fetch(offer + 1, &text).is_err());
        assert!(
            b.memory_fetch(
                offer,
                &Format {
                    id: 2,
                    name: String::new()
                }
            )
            .is_err()
        );
        // The other direction uses the same exchange.
        let reply = b
            .memory_offer(vec![(text.clone(), b"back".to_vec())], Vec::new())
            .unwrap();
        let (seen, _) = a.memory_wait_offer(0, Duration::from_secs(5)).unwrap();
        assert_eq!(seen, reply);
        assert_eq!(a.memory_fetch(reply, &text).unwrap(), b"back");
    }

    #[test]
    fn files_are_listed_and_read_in_blocks() {
        for kind in [transfer::kind::CLIPBOARD, transfer::kind::DRAG] {
            let (_runtime, a, b) = pair(kind);
            let files = vec![
                (
                    FileItem {
                        path: "folder".into(),
                        attributes: 0x10,
                        mtime: 1,
                        size: 0,
                    },
                    Vec::new(),
                ),
                (
                    FileItem {
                        path: "folder\\empty.txt".into(),
                        attributes: 0x20,
                        mtime: 2,
                        size: 0,
                    },
                    Vec::new(),
                ),
                (
                    FileItem {
                        path: "folder\\small.txt".into(),
                        attributes: 0x20,
                        mtime: 3,
                        size: 5,
                    },
                    b"hello".to_vec(),
                ),
                (
                    FileItem {
                        path: "folder\\big.bin".into(),
                        attributes: 0x20,
                        mtime: 4,
                        size: 9 * 1024 * 1024 + 3,
                    },
                    blob(9 * 1024 * 1024 + 3, 3),
                ),
            ];
            let offer = a.memory_offer(Vec::new(), files.clone()).unwrap();
            let (seen, formats) = b.memory_wait_offer(0, Duration::from_secs(5)).unwrap();
            assert_eq!(seen, offer);
            assert_eq!(formats, file_formats());
            let list = b.memory_list(offer).unwrap();
            assert_eq!(
                list,
                files.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>()
            );
            for (index, (item, data)) in files.iter().enumerate() {
                if item.attributes & 0x10 != 0 {
                    continue;
                }
                let got = b.memory_read(offer, index as u32, item.size).unwrap();
                assert_eq!(
                    sha2::Sha256::digest(&got),
                    sha2::Sha256::digest(data),
                    "{}",
                    item.path
                );
            }
            b.memory_release(offer);
        }
    }

    fn bitmap() -> (Format, Vec<u8>) {
        let image = Format {
            id: 8,
            name: String::new(),
        };
        // BITMAPINFOHEADER and one 32-bit BGRA pixel.
        let mut dib = vec![0u8; 44];
        dib[0] = 40;
        dib[4] = 1;
        dib[8] = 1;
        dib[12] = 1;
        dib[14] = 32;
        dib[40..].copy_from_slice(&[0x10, 0x20, 0x30, 0xff]);
        (image, dib)
    }

    #[cfg(feature = "controller")]
    #[test]
    fn controller_waits_for_permissions_and_keeps_pull_when_control_is_revoked() -> Result<()> {
        use crate::diagnostics::performance::PerformanceMonitor;
        use crate::features::stream_control::{
            controller::handle::{ControlEndpoints, MouseMode, StreamControlHandle},
            wire::{self, ClipboardPermission, SessionBody},
        };
        use crate::media::{ConnectionMediaOptions, LocalDisplayInfo};
        use crate::protocol::{
            host_event::encode_permissions,
            peer::{channel, feature},
        };
        use farwing_protocol::caps::{CLIPBOARD, CONTROL, FILES};

        let (_runtime, host, viewer) = pair(transfer::kind::CLIPBOARD);
        host.host_role();
        let hello = peer::hello(&[feature::CLIPBOARD, feature::CLIPBOARD_FILES]);
        let (control, _outgoing, _replies) = StreamControlHandle::new(
            ConnectionMediaOptions::default().resolve(LocalDisplayInfo::FALLBACK)?,
            PerformanceMonitor::new(""),
            ControlEndpoints {
                clipboard: Arc::new(viewer.clipboard.clone()),
                ..ControlEndpoints::watching()
            },
            hello.clone(),
        );
        let permit = |caps: &[&str]| {
            control.handle_protocol_message(&encode_permissions(
                caps.iter().map(|c| (*c).to_owned()).collect(),
            ))
        };
        control.set_transport_connected(true);
        control.set_data_channel_open(channel::CONTROL, true);
        control.set_data_channel_open(channel::SESSION, true);
        control.handle_protocol_message(&peer::hello_response(&hello, 1))?;
        control.mouse().enable(MouseMode::Remote, true)?;
        control.set_clipboard_enabled(true)?;
        assert!(control.granted().is_none());
        assert!(!viewer.snapshot().active && viewer.pull().is_err());

        permit(&[CLIPBOARD, CONTROL, FILES])?;
        assert!(viewer.snapshot().auto && !viewer.session().file_allowed());
        control.handle_protocol_message(&wire::push(SessionBody::ClipboardFiles(
            ClipboardPermission { enabled: true },
        )))?;
        assert!(viewer.session().file_allowed());
        permit(&[CLIPBOARD, CONTROL])?;
        assert!(viewer.snapshot().auto && !viewer.session().file_allowed());
        let (image, dib) = bitmap();
        let offer = host.memory_offer(vec![bitmap()], vec![])?;
        assert_eq!(
            viewer.memory_wait_offer(0, Duration::from_secs(3))?.0,
            offer
        );
        assert_eq!(viewer.memory_fetch(offer, &image)?, dib);

        permit(&[CLIPBOARD])?;
        assert!(viewer.snapshot().active && !viewer.snapshot().auto);
        assert_eq!(viewer.pull()?, 1);
        assert_eq!(viewer.memory_fetch(offer, &image)?, dib);
        permit(&[CONTROL, FILES])?;
        assert!(control.granted().is_some());
        assert!(!viewer.snapshot().active && viewer.pull().is_err());

        permit(&[CLIPBOARD, CONTROL, FILES])?;
        assert!(viewer.snapshot().auto && viewer.session().file_allowed());
        control.set_data_channel_open(channel::SESSION, false);
        control.set_data_channel_open(channel::SESSION, true);
        control.handle_protocol_message(&peer::hello_response(&hello, 2))?;
        assert!(control.granted().is_none() && !viewer.snapshot().active);
        permit(&[CLIPBOARD, CONTROL, FILES])?;
        assert!(viewer.snapshot().active && !viewer.session().file_allowed());
        Ok(())
    }

    #[test]
    fn mixed_bitmap_and_file_share_one_offer_across_sync_and_pull() -> Result<()> {
        let (_runtime, host, viewer) = pair(transfer::kind::CLIPBOARD);
        host.host_role();
        let (image, dib) = bitmap();
        let mut bmp = b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0".to_vec();
        bmp.extend_from_slice(&dib);
        let file = FileItem {
            path: "screenshot.bmp".into(),
            attributes: 0x20,
            mtime: 133_700_000_000_000_000,
            size: bmp.len() as u64,
        };
        let publish = || {
            host.memory_offer(
                vec![(image.clone(), dib.clone())],
                vec![(file.clone(), bmp.clone())],
            )
        };
        let mut previous = 0;
        for (automatic, files) in [(true, true), (true, false), (false, true), (false, false)] {
            viewer.policy(true, automatic, files);
            let offer = publish()?;
            if !automatic {
                viewer.pull()?;
            }
            let (seen, formats) = viewer.memory_wait_offer(previous, Duration::from_secs(5))?;
            assert_eq!(seen, offer);
            assert!(formats.contains(&image));
            assert_eq!(viewer.memory_fetch(seen, &image)?, dib);
            if files {
                assert!(file_formats().iter().all(|f| formats.contains(f)));
                assert_eq!(viewer.memory_list(seen)?, [file.clone()]);
                assert_eq!(viewer.memory_read(seen, 0, file.size)?, bmp);
                viewer.memory_release(seen);
            } else {
                assert!(viewer.memory_list(seen).is_err());
                assert!(viewer.memory_read(seen, 0, file.size).is_err());
            }
            previous = seen;
        }
        Ok(())
    }

    #[test]
    fn pull_copies_the_host_clipboard_without_automatic_sync() {
        let (_runtime, host, viewer) = pair(transfer::kind::CLIPBOARD);
        host.host_role();
        let text = Format {
            id: 13,
            name: String::new(),
        };
        // The viewer does not sync automatically: the host's offer is not
        // applied, but a pull installs it.
        viewer.policy(true, false, true);
        let offer = host
            .memory_offer(vec![(text.clone(), b"pulled".to_vec())], Vec::new())
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            viewer
                .memory_wait_offer(0, Duration::from_millis(100))
                .is_err()
        );
        assert_eq!(viewer.pull().unwrap(), 1);
        let (seen, _) = viewer.memory_wait_offer(0, Duration::from_secs(5)).unwrap();
        assert_eq!(seen, offer);
        assert_eq!(viewer.memory_fetch(offer, &text).unwrap(), b"pulled");
        // Only the host answers a pull.
        assert!(host.pull().is_err());
    }

    #[test]
    fn suspended_exchange_refuses_requests() {
        let (_runtime, a, b) = pair(transfer::kind::CLIPBOARD);
        let text = Format {
            id: 13,
            name: String::new(),
        };
        let offer = a
            .memory_offer(vec![(text.clone(), blob(100 * 1024, 4))], Vec::new())
            .unwrap();
        b.memory_wait_offer(0, Duration::from_secs(5)).unwrap();
        let epoch = a.epoch();
        assert!(a.delivery_allowed(epoch));
        a.suspend();
        assert!(!a.delivery_allowed(epoch));
        let started = std::time::Instant::now();
        assert!(b.memory_fetch(offer, &text).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// Deliver frames explicitly so the receiver can suspend between chunks.
    fn queued(
        runtime: &tokio::runtime::Runtime,
        clipboard: &Clipboard,
    ) -> impl Fn() -> (u64, Vec<u8>) {
        let (tx, rx) = std::sync::mpsc::channel();
        runtime.spawn(clipboard.sender(move |epoch, bytes| {
            tx.send((epoch, bytes)).unwrap();
            std::future::ready(Ok(()))
        }));
        move || rx.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn revocation_aborts_only_the_registered_clipboard_stream() -> Result<()> {
        use transfer::kind::{CLIPBOARD, DRAG};
        let runtime = runtime();
        let source = MemoryClipboard::new(CLIPBOARD);
        let viewer = MemoryClipboard::new(CLIPBOARD);
        let from_source = queued(&runtime, &source);
        let from_viewer = queued(&runtime, &viewer);
        let format = Format {
            id: 8,
            name: String::new(),
        };
        // Withhold credit so the sender cannot finish before the abort arrives.
        let data = vec![7; transfer::INITIAL_WINDOW as usize + 1];
        let offer = source.memory_offer(vec![(format.clone(), data)], vec![])?;
        assert!(viewer.receive(&from_source().1)?);
        let fetch = |offer| {
            let viewer = viewer.clone();
            let format = format.clone();
            runtime.spawn_blocking(move || viewer.memory_fetch(offer, &format))
        };
        let pending = fetch(offer);
        assert!(source.receive(&from_viewer().1)?);
        assert!(viewer.receive(&from_source().1)?);
        let first = from_source().1;
        let mut chunk =
            transfer::Chunk::decode(peer::body_of(FrameType::Transfer, &first).unwrap())?;
        let flow = |kind| {
            peer::message(
                FrameType::Flow,
                &transfer::Flow {
                    channel: transfer::channel::BULK,
                    stream: chunk.stream,
                    credit: transfer::INITIAL_WINDOW,
                    kind,
                },
            )
        };
        // The same stream number on the drag exchange belongs to neither peer here.
        chunk.kind = DRAG;
        assert!(!viewer.receive(&peer::message(FrameType::Transfer, &chunk))?);
        assert!(!source.receive(&flow(DRAG))?);
        assert!(source.receive(&flow(CLIPBOARD))?);
        assert!(viewer.receive(&first)?);
        let late = from_source().1;
        let epoch = viewer.epoch();
        viewer.suspend();
        assert!(!viewer.delivery_allowed(epoch));
        let (cleanup, abort) = from_viewer();
        assert!(viewer.delivery_allowed(cleanup));
        assert!(source.receive(&abort)?);
        assert!(!source.receive(&flow(CLIPBOARD))?);
        assert_eq!(
            runtime.block_on(pending)?.unwrap_err().to_string(),
            t().features.clipboard_cancelled
        );

        viewer.policy(true, true, true);
        assert!(!viewer.receive(&late)?);
        let next = source.memory_offer(vec![(format.clone(), b"new".to_vec())], vec![])?;
        // Chunks already in flight can precede the next offer.
        while !viewer.receive(&from_source().1)? {}
        assert_eq!(viewer.memory_wait_offer(offer, Duration::ZERO)?.0, next);
        let resumed = fetch(next);
        assert!(source.receive(&from_viewer().1)?);
        assert!(viewer.receive(&from_source().1)?);
        assert_eq!(runtime.block_on(resumed)??, b"new");
        Ok(())
    }
}
