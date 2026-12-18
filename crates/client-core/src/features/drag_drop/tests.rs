//! The two real drag actors and their private file exchanges share a process.
//! Only the desktop source and drop target are replaced by in-memory items.
use super::*;
use crate::features::clipboard::{memory::MemoryClipboard, wire::FileItem};
use crate::transport::transfer;
use anyhow::Context;

const POINT: Point = Point {
    screen: 7,
    x: 1.,
    y: 1.,
};
const SIZE: usize = 2 * transfer::CHUNK + 17;

fn contents() -> Vec<u8> {
    (0..SIZE).map(|i| (i % 251) as u8).collect()
}

#[derive(Clone)]
struct Offer {
    files: MemoryClipboard,
    done: Arc<AtomicBool>,
}

impl FileOffer for Offer {
    fn prepare(&self) -> Result<FileSummary> {
        let (id, _) = self.files.memory_wait_offer(0, Duration::from_secs(3))?;
        file_summary(self.files.memory_list(id)?.iter())
    }

    fn dragging(&self, _: bool) {}
    fn cancel(&self) {
        self.files.suspend();
    }

    fn status(&self) -> FileOfferStatus {
        let done = self.done.load(Ordering::Acquire);
        FileOfferStatus {
            bytes_read: if done { SIZE as u64 } else { 0 },
            completed: done.then_some(Ok(())),
        }
    }
}

struct Target {
    offer: Offer,
    guard: Guard,
    notify: Notify<Event>,
}

impl DragSession for Target {
    fn position(&self, _: Position) {}
    fn cancel(&self) {
        (self.notify)(Event::Finished {
            accepted: false,
            effect: 0,
            error: None,
        });
    }

    fn commit(&self, _: Position) -> Result<()> {
        ensure!((self.guard)(), "released after revocation");
        (self.notify)(Event::Released);
        let offer = self.offer.clone();
        let notify = self.notify.clone();
        tokio::task::spawn_blocking(move || {
            let read = || -> Result<()> {
                let (id, _) = offer.files.memory_wait_offer(0, Duration::ZERO)?;
                let data = offer.files.memory_read(id, 0, SIZE as u64)?;
                offer.files.memory_release(id);
                ensure!(data == contents(), "drop contents differ");
                Ok(())
            };
            let result = read();
            offer.done.store(result.is_ok(), Ordering::Release);
            notify(Event::Finished {
                accepted: result.is_ok(),
                effect: wire::COPY,
                error: result.err().map(|e| e.to_string()),
            });
        });
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Desktop(Role);

struct Capture(Notify<PortalEvent<Desktop>>);

impl Backend for Desktop {
    type Files = MemoryClipboard;
    type Offer = Offer;
    type Session = Target;
    type Portal = Capture;
    type Original = Self;

    fn desktop_available(&self) -> bool {
        true
    }
    fn left_held(&self) -> bool {
        true
    }
    fn wake_viewer(&self, _: u64) {}

    fn isolated_files(&self, _: Guard) -> (Self::Files, mpsc::Receiver<Offer>) {
        let files = MemoryClipboard::new(transfer::kind::DRAG);
        let (tx, rx) = mpsc::channel(1);
        // The receiver's blocking prepare waits for the actual peer offer.
        tx.try_send(Offer {
            files: files.clone(),
            done: Arc::default(),
        })
        .unwrap();
        (files, rx)
    }

    async fn publish_files(&self, files: Self::Files, paths: Vec<PathBuf>) -> Result<FileSummary> {
        let item = FileItem {
            path: paths[0].to_string_lossy().into_owned(),
            size: SIZE as u64,
            ..Default::default()
        };
        let summary = file_summary(std::iter::once(&item))?;
        files.memory_offer(vec![], vec![(item, contents())])?;
        Ok(summary)
    }

    fn selection(&self, _: &[PathBuf]) -> Result<wire::DragImage> {
        Ok(wire::DragImage::default())
    }

    fn start(
        &self,
        position: Option<Position>,
        offer: Offer,
        identity: Option<Identity>,
        image: Option<wire::DragImage>,
        guard: Guard,
        notify: Notify<Event>,
    ) -> Result<Target> {
        ensure!(image.is_some() && guard(), "unavailable drop target");
        ensure!(
            position.is_some() == (self.0 == Role::Host),
            "wrong target desktop"
        );
        match position {
            Some(point) => {
                ensure!(point == Position { x: -1, y: 599 }, "wrong screen position");
                ensure!(identity.is_none(), "a normal drop has no source marker");
            }
            None => ensure!(identity.is_some(), "missing return marker"),
        }
        notify(Event::Feedback(wire::COPY));
        Ok(Target {
            offer,
            guard,
            notify,
        })
    }

    fn portal(
        &self,
        position: Position,
        preserve: bool,
        guard: Guard,
        notify: Notify<PortalEvent<Self>>,
    ) -> Result<Capture> {
        ensure!(
            self.0 == Role::Host && guard() && preserve,
            "no source gesture"
        );
        ensure!(
            position == Position { x: -1, y: 599 },
            "wrong source screen"
        );
        notify(PortalEvent::Captured(vec!["picture.bin".into()], true));
        Ok(Capture(notify))
    }
}

impl Portal for Capture {
    fn resume(&self, position: Position) {
        assert_eq!(position, Position { x: -400, y: 300 });
        (self.0)(PortalEvent::Resumed(Desktop(Role::Host)));
    }
}
impl OriginalDrag for Desktop {
    fn live(&self) -> bool {
        true
    }
    fn cancel(&self) -> Result<()> {
        panic!("cancelled an original gesture that was handed back")
    }
}

fn screen() -> Screen {
    Screen {
        id: POINT.screen,
        width: 800,
        height: 600,
        left: -800,
        top: 0,
        device_name: "test".into(),
        display_name: "test".into(),
        primary: false,
        fps: 60,
        dpi_scale: None,
        hdr: false,
        adapter: 1,
        render_adapter: None,
        identity: None,
    }
}

struct Pair {
    viewer: Endpoint<Desktop>,
    host: Endpoint<Desktop>,
    to_host: mpsc::Receiver<Outgoing>,
    to_viewer: mpsc::Receiver<Outgoing>,
}

impl Pair {
    async fn new() -> Result<Self> {
        let (viewer, to_host) = Endpoint::new(Role::Controller, Desktop(Role::Controller));
        let (host, to_viewer) = Endpoint::new(Role::Host, Desktop(Role::Host));
        viewer.enable(true);
        let mut pair = Self {
            viewer,
            host,
            to_host,
            to_viewer,
        };
        pair.connect(1).await?;
        Ok(pair)
    }

    async fn connect(&mut self, token: u64) -> Result<()> {
        self.host.host_policy(token, true, vec![screen()]);
        self.until(|p| matches!(p, Payload::Available(true)))
            .await?;
        assert!(self.viewer.available());
        Ok(())
    }

    async fn begin(&mut self) -> Result<Arc<Ticket<Desktop>>> {
        let ticket = self.viewer.begin(vec!["picture.bin".into()], POINT)?;
        self.until(|p| matches!(p, Payload::Feedback(f) if f.ready))
            .await?;
        assert_eq!(ticket.snapshot().stage, Stage::Dragging);
        assert!(self.viewer.pointer_owned() && self.host.pointer_owned());
        Ok(ticket)
    }

    async fn until(&mut self, received: impl Fn(&Payload) -> bool) -> Result<()> {
        self.until_from(Role::Host, received).await
    }

    async fn until_from(
        &mut self,
        source: Role,
        received: impl Fn(&Payload) -> bool,
    ) -> Result<()> {
        let mut replies = 0;
        let mut reached = false;
        loop {
            let (out, target, from) = tokio::select! {
                packet = self.to_host.recv() => (packet, &self.host, Role::Controller),
                packet = self.to_viewer.recv() => (packet, &self.viewer, Role::Host),
            };
            let out = out.context("drag channel closed")?;
            assert!(target.receive(&out.data)?);
            if out.bulk {
                assert_eq!(transfer::kind_of(&out.data), Some(transfer::kind::DRAG));
                continue;
            }
            let packet = wire::decode(&out.data)?.context("missing DRAG frame")?;
            match packet.payload.unwrap() {
                Payload::Hello(1) => replies += 1,
                Payload::HelloAck(1) => {
                    replies -= 1;
                    if reached && replies == 0 {
                        return Ok(());
                    }
                }
                payload if from == source && !reached && received(&payload) => {
                    // receive() only enqueues. A repeated Hello with the same
                    // token acknowledges that all earlier commands were applied.
                    reached = true;
                    replies += 1;
                    self.viewer.receive(&wire::encode(Packet {
                        token: packet.token,
                        payload: Some(Payload::Hello(1)),
                        ..Default::default()
                    })?)?;
                }
                _ => {}
            }
        }
    }
}

#[tokio::test]
async fn returning_a_reverse_drag_restores_the_held_press_and_releases_both_pointers() -> Result<()>
{
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut pair = Pair::new().await?;
        let (sent, mut resumed) = mpsc::unbounded_channel();
        let source = ReleaseSource {
            current: Some(Arc::new(|| true)),
            resume: Some(Arc::new(move |point, left| {
                sent.send((point, left)).is_ok()
            })),
            wake: None,
            release: None,
        };
        let ticket = pair.viewer.probe(POINT, source)?;
        pair.until_from(
            Role::Controller,
            |p| matches!(p, Payload::Feedback(f) if f.ready),
        )
        .await?;
        assert_eq!(ticket.snapshot().stage, Stage::Dragging);
        assert!(pair.viewer.pointer_owned() && pair.host.pointer_owned());
        let enter = Point {
            x: 0.5,
            y: 0.5,
            ..POINT
        };
        let latest = Point { x: 0.25, ..enter };
        ticket.return_enter(enter, Arc::new(move || Some(latest)))?;
        assert_eq!(ticket.snapshot().stage, Stage::Returning);
        pair.until_from(Role::Controller, |p| {
            matches!(p, Payload::HandoffDone(true))
        })
        .await?;
        assert_eq!(resumed.try_recv()?, (latest, true));
        assert_eq!(ticket.snapshot().stage, Stage::Cancelled);
        assert!(!pair.viewer.pointer_owned() && !pair.host.pointer_owned());
        assert_eq!(pair.viewer.shared.source_held.load(Ordering::Acquire), 0);
        // Process the handoff on the host before its endpoint is dropped.
        pair.connect(2).await?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn drop_reads_the_drag_offer_over_bulk_and_releases_the_pointer() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut pair = Pair::new().await?;
        let ticket = pair.begin().await?;
        let summary = ticket.snapshot().summary.unwrap();
        assert_eq!(summary.first_name, "picture.bin");
        assert_eq!(summary.bytes, SIZE as u64);
        ticket.commit(POINT)?;
        pair.until(|p| matches!(p, Payload::Finished(f) if f.stage >= 2))
            .await?;
        let result = ticket.snapshot();
        assert_eq!(result.stage, Stage::Complete, "{:?}", result.error);
        assert_eq!(result.bytes_read, SIZE as u64);
        assert!(!pair.viewer.pointer_owned() && !pair.host.pointer_owned());
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn cancelled_revoked_and_replaced_drags_cannot_commit() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut pair = Pair::new().await?;
        for action in 0..3 {
            let ticket = pair.begin().await?;
            match action {
                0 => ticket.cancel(),
                1 => pair.host.host_policy(1, false, vec![screen()]),
                _ => pair.connect(3).await?,
            }
            if action != 2 {
                pair.until(|p| matches!(p, Payload::Finished(f) if f.stage == 3))
                    .await?;
            }
            assert_eq!(ticket.snapshot().stage, Stage::Cancelled);
            assert!(ticket.commit(POINT).is_err());
            assert!(!pair.viewer.pointer_owned() && !pair.host.pointer_owned());
            if action == 1 {
                assert!(!pair.viewer.available());
                pair.connect(2).await?;
            }
        }
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn an_unknown_screen_rejects_the_drop_and_allows_the_next_drag() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut pair = Pair::new().await?;
        let missing = Point {
            screen: POINT.screen + 1,
            ..POINT
        };
        let ticket = pair.viewer.begin(vec!["missing.bin".into()], missing)?;
        pair.until(|p| matches!(p, Payload::Finished(f) if f.stage == 4))
            .await?;
        assert_eq!(ticket.snapshot().stage, Stage::Failed);
        assert!(!pair.viewer.pointer_owned() && !pair.host.pointer_owned());

        let next = pair.begin().await?;
        let mut changed = screen();
        changed.left = 0;
        pair.host.host_policy(1, true, vec![changed]);
        pair.until(
            |p| matches!(p, Payload::Finished(f) if f.reason == wire::reason::LAYOUT_CHANGED),
        )
        .await?;
        assert_eq!(next.snapshot().stage, Stage::Failed);
        assert!(next.commit(POINT).is_err());
        assert!(!pair.viewer.pointer_owned() && !pair.host.pointer_owned());
        Ok(())
    })
    .await?
}

#[cfg(feature = "controller")]
pub(super) fn viewer_backend() -> impl Backend {
    Desktop(Role::Controller)
}
