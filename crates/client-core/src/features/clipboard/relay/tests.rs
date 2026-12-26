use super::*;
use crate::features::clipboard::{
    Backend, Clipboard, is_bulk, memory::MemoryClipboard, transport::lock,
};
use crate::transport::transfer::{CHUNK, kind::CLIPBOARD, kind::DRAG};
use std::sync::{Mutex, atomic::AtomicUsize};
use std::time::Duration;

struct Original {
    controller: MemoryClipboard,
    offer: u32,
}

impl RelaySource for Original {
    fn valid(&self) -> bool {
        self.controller.snapshot().active
    }
    fn data(&self, format: &Format) -> Result<Bytes> {
        self.controller
            .memory_fetch(self.offer, format)
            .map(Bytes::from)
    }
    fn list(&self) -> Result<Vec<FileItem>> {
        self.controller.memory_list(self.offer)
    }
    fn read(&self, index: u32, offset: u64, length: usize) -> Result<Vec<u8>> {
        self.controller.session().read_file(
            self.controller.epoch(),
            self.offer,
            index,
            offset,
            length,
        )
    }
}

#[derive(Default)]
struct Forward(Mutex<Option<Relay>>);

impl Backend for Arc<Forward> {
    fn offer(&self, _: &Arc<Session>, _: u64, _: u32, _: Vec<Format>, _: bool) -> Result<()> {
        panic!("unexpected reverse offer")
    }
    fn request(&self, session: &Arc<Session>, epoch: u64, id: u32, body: Body) -> Result<()> {
        let relay = lock(&self.0).clone().unwrap();
        relay.serve(session, epoch, id, body)
    }
    fn release(&self, _: u64, offer: u32) -> Result<()> {
        let relay = lock(&self.0).clone().unwrap();
        assert_eq!(offer, relay.offer());
        relay.release();
        Ok(())
    }
}

fn connect(from: &Clipboard, to: &Clipboard) {
    let remote = to.clone();
    tokio::spawn(from.sender(move |_, packet| {
        let result = remote.receive(&packet);
        async move { result.map(drop) }
    }));
}

fn image() -> Format {
    Format {
        id: 0xc01f,
        name: "PNG".into(),
    }
}

#[test]
fn both_sides_must_be_current_automatic_controller_sessions() -> Result<()> {
    let source = MemoryClipboard::new(CLIPBOARD);
    let original = Arc::new(Original {
        controller: source.clone(),
        offer: 3,
    });
    let target = MemoryClipboard::new(CLIPBOARD);
    let publish = |to: &Clipboard, epoch| {
        Relay::publish(
            source.session(),
            epoch,
            original.clone(),
            vec![image()],
            to.session(),
        )
    };
    let epoch = source.epoch();
    assert!(publish(&source, epoch)?.is_none());
    assert!(publish(&MemoryClipboard::new(DRAG), epoch)?.is_none());
    target.set_enabled(false)?;
    assert!(publish(&target, epoch)?.is_none());
    target.set_enabled(true)?;
    source.policy(true, false, true);
    assert!(publish(&target, source.epoch())?.is_none());
    source.policy(true, true, true);
    assert!(publish(&target, epoch)?.is_none());
    target.host_role();
    assert!(publish(&target, source.epoch())?.is_none());
    source.host_role();
    assert!(publish(&MemoryClipboard::new(CLIPBOARD), source.epoch())?.is_none());
    Ok(())
}

// B and C are hosts. A has one independent controller session with each.
#[test]
fn relay_serves_the_original_host_only_via_the_bound_recipient() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _enter = runtime.enter();
    let b = MemoryClipboard::new(CLIPBOARD);
    b.host_role();
    let input = MemoryClipboard::new(CLIPBOARD);
    let bridge = Arc::new(Forward::default());
    let output = Clipboard::new(bridge.clone(), CLIPBOARD, None);
    output.set_enabled(true)?;
    output.policy(true, true, true);
    let c = MemoryClipboard::new(CLIPBOARD);
    c.host_role();
    connect(&b, &input);
    connect(&input, &b);
    connect(&c, &output);
    let sink = c.clone();
    let origin = input.clone();
    let revoke = Arc::new(AtomicBool::new(false));
    let on_chunk = revoke.clone();
    let delivered = Arc::new(AtomicUsize::new(0));
    let chunks = delivered.clone();
    tokio::spawn(output.sender(move |_, packet| {
        let result = sink.receive(&packet);
        if is_bulk(&packet) && on_chunk.load(Ordering::Acquire) {
            chunks.fetch_add(1, Ordering::AcqRel);
            origin.set_files(false);
        }
        async move { result.map(drop) }
    }));
    let bytes = vec![0x62; 3 * CHUNK];
    let file = FileItem {
        path: "source.bin".into(),
        attributes: 0x20,
        mtime: 1,
        size: bytes.len() as u64,
    };
    let picture = b"picture".to_vec();
    let offer = b.memory_offer(
        vec![(image(), picture.clone())],
        vec![(file.clone(), bytes.clone())],
    )?;
    let (_, formats) = input.memory_wait_offer(0, Duration::from_secs(3))?;
    let source = Arc::new(Original {
        controller: input.clone(),
        offer,
    });
    let publish = || -> Result<Relay> {
        let relay = Relay::publish(
            input.session(),
            input.epoch(),
            source.clone(),
            formats.clone(),
            output.session(),
        )?
        .unwrap();
        *lock(&bridge.0) = Some(relay.clone());
        Ok(relay)
    };
    let relay = publish()?;
    assert!(relay.from_session(input.session().id()));
    let (first, received) = c.memory_wait_offer(0, Duration::from_secs(3))?;
    assert_eq!(first, relay.offer());
    assert_eq!(received, formats);
    assert_eq!(c.memory_fetch(first, &image())?, picture);
    assert!(
        c.memory_fetch(
            first,
            &Format {
                id: image().id,
                name: "another".into()
            }
        )
        .is_err()
    );
    assert!(c.memory_read(first, 0, file.size).is_err());
    assert_eq!(c.memory_list(first)?, [file.clone()]);
    assert_eq!(c.memory_read(first, 0, file.size)?, bytes);
    c.memory_release(first);
    assert!(c.memory_read(first, 0, file.size).is_err());
    assert_eq!(c.memory_fetch(first, &image())?, picture);

    output.set_files(false);
    assert!(c.memory_fetch(first, &image()).is_err());
    publish()?;
    let (second, received) = c.memory_wait_offer(first, Duration::from_secs(3))?;
    assert_eq!(received, [image()]);
    assert!(c.memory_list(second).is_err());
    assert_eq!(c.memory_fetch(second, &image())?, picture);

    output.set_files(true);
    publish()?;
    let (third, _) = c.memory_wait_offer(second, Duration::from_secs(3))?;
    assert_eq!(c.memory_list(third)?, [file.clone()]);
    revoke.store(true, Ordering::Release);
    assert!(c.memory_read(third, 0, file.size).is_err());
    assert_eq!(delivered.load(Ordering::Acquire), 1);
    input.set_files(true);
    assert!(c.memory_fetch(third, &image()).is_err());
    Ok(())
}
