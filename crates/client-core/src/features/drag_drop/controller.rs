//! Current controller session/bulk binding: `DRAG` frames on the session
//! channel, the file exchange's `TRANSFER`/`FLOW` on the bulk channel
//! through its shared writer gate.
use super::{Backend, Endpoint, Identity, ReleaseSource, Role, Stage, Ticket, lock};
use crate::features::remote_input::RemoteInput;
use crate::features::stream_control::controller::handle::endpoints::DragDrop;
use crate::i18n::t;
use crate::protocol::drag_drop::{self as wire, Payload, Point};
use crate::session::controller::channels::{AppFrame, ChannelFeatures, Refusal};
use anyhow::{Result, ensure};
use bytes::Bytes;
use farwing_net::channel::{Channel, WeakChannel};
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::mpsc;

/// Use clones of the same controller for the input policy and channel routing.
#[derive(Clone)]
pub struct Controller<B: Backend> {
    backend: B,
    binding: Arc<Mutex<Binding<B>>>,
    pointer_owner: Arc<AtomicU64>,
    source_held: Arc<AtomicU64>,
}

struct Binding<B: Backend> {
    text: WeakChannel,
    file: WeakChannel,
    endpoint: Option<Endpoint<B>>,
    reverse: Vec<(u64, Arc<Ticket<B>>)>,
    active: Weak<Ticket<B>>,
    reverse_owner: Option<u64>,
    workers: Vec<tokio::task::JoinHandle<()>>,
    enabled: bool,
    seen_native: bool,
    error: Option<String>,
}
impl<B: Backend> Binding<B> {
    fn stop(&mut self) {
        self.reverse_owner = None;
        for (_, ticket) in self.reverse.drain(..) {
            ticket.cancel();
        }
        if let Some(endpoint) = self.endpoint.take() {
            endpoint.close();
            endpoint.shared.pointer_owner.store(0, Ordering::Release);
            endpoint.shared.source_held.store(0, Ordering::Release);
        }
        for worker in self.workers.drain(..) {
            worker.abort();
        }
    }
}
impl<B: Backend> Drop for Binding<B> {
    fn drop(&mut self) {
        self.stop();
    }
}
impl<B: Backend> ChannelFeatures for Controller<B> {
    fn bind(&self, channel: &Channel) {
        let mut binding = lock(&self.binding);
        let slot = match channel.label() {
            crate::protocol::peer::channel::SESSION => &mut binding.text,
            crate::protocol::peer::channel::BULK => &mut binding.file,
            _ => return,
        };
        let channel = channel.downgrade();
        let replaced = slot.upgrade().is_some() && !slot.ptr_eq(&channel);
        *slot = channel;
        if replaced {
            binding.stop();
            binding.seen_native = false;
            binding.error = None;
        }
        if binding.endpoint.is_some() {
            return;
        }
        let (Some(text), Some(file)) = (binding.text.upgrade(), binding.file.upgrade()) else {
            return;
        };
        let (endpoint, mut output) = Endpoint::<B>::with_input_flags(
            Role::Controller,
            self.backend.clone(),
            self.pointer_owner.clone(),
            self.source_held.clone(),
        );
        endpoint.enable(binding.enabled);
        let (control_tx, control_rx) = mpsc::channel(16);
        let (bulk_tx, bulk_rx) = mpsc::channel(16);
        let state = Arc::downgrade(&self.binding);
        let active = endpoint.clone();
        binding.workers.push(tokio::spawn(async move {
            while let Some(packet) = output.recv().await {
                let sender = if packet.bulk { &bulk_tx } else { &control_tx };
                if sender.send(packet.data).await.is_err() {
                    fail(
                        &state,
                        &active,
                        t().features.drag_send_channel_closed.into(),
                    );
                    break;
                }
            }
        }));
        binding.workers.push(tokio::spawn(write(
            text,
            control_rx,
            Arc::downgrade(&self.binding),
            endpoint.clone(),
        )));
        binding.workers.push(tokio::spawn(write(
            file,
            bulk_rx,
            Arc::downgrade(&self.binding),
            endpoint.clone(),
        )));
        binding.endpoint = Some(endpoint);
    }
    fn receive(
        &self,
        frame: AppFrame,
        data: &Bytes,
        channel: Option<&Channel>,
    ) -> Result<(), Refusal> {
        let Some(channel) = channel else {
            return Ok(());
        };
        let AppFrame::Drag { bulk } = frame;
        self.receive_bound(channel, data, bulk)
            .map_err(|error| ("native drag", error))
    }

    fn closed(&self, channel: Option<&Channel>) {
        let Some(channel) = channel else { return };
        let mut binding = lock(&self.binding);
        let channel = channel.downgrade();
        if binding.text.ptr_eq(&channel) || binding.file.ptr_eq(&channel) {
            binding.stop();
            binding.text = WeakChannel::default();
            binding.file = WeakChannel::default();
            binding.seen_native = false;
            binding.error = None;
        }
    }
}
impl<B: Backend> DragDrop for Controller<B> {
    fn enable(&self, enabled: bool) {
        let mut binding = lock(&self.binding);
        binding.enabled = enabled;
        if let Some(endpoint) = &binding.endpoint {
            endpoint.enable(enabled && binding.error.is_none());
        }
    }
}
impl<B: Backend> Controller<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            binding: Arc::new(Mutex::new(Binding {
                text: WeakChannel::default(),
                file: WeakChannel::default(),
                endpoint: None,
                reverse: Vec::new(),
                active: Weak::new(),
                reverse_owner: None,
                workers: Vec::new(),
                enabled: false,
                seen_native: false,
                error: None,
            })),
            pointer_owner: Arc::default(),
            source_held: Arc::default(),
        }
    }

    /// A `DRAG` frame (session channel) or `TRANSFER`/`FLOW` of a drag's
    /// file exchange (bulk channel).
    fn receive_bound(&self, channel: &Channel, bytes: &[u8], bulk: bool) -> Result<()> {
        let mut binding = lock(&self.binding);
        let current = if bulk { &binding.file } else { &binding.text };
        if !current.ptr_eq(&channel.downgrade()) {
            return Ok(());
        }
        if bulk {
            // The dispatcher has already classified the bulk stream as DRAG.
            if let Some(endpoint) = &binding.endpoint {
                endpoint.transfer(bytes)?;
            }
            return Ok(());
        }
        let packet = wire::decode(bytes)?
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.drag_marker_missing))?;
        if matches!(&packet.payload, Some(Payload::Hello(1))) {
            if !binding.seen_native {
                tracing::info!("native file drag capability negotiated");
            }
            binding.seen_native = true;
        }
        if let Some(endpoint) = &binding.endpoint {
            endpoint.incoming(packet)?;
        }
        Ok(())
    }
    pub fn handoff_pending(&self) -> bool {
        self.source_held.load(Ordering::Acquire) != 0
    }
    pub fn probe(&self, owner: u64, point: Point, input: RemoteInput) -> Result<()> {
        ensure!(self.available(), "{}", t().features.drag_out_unsupported);
        let mut binding = lock(&self.binding);
        ensure!(
            binding.reverse.len() < 4,
            "{}",
            t().features.drag_out_too_many
        );
        let endpoint = binding
            .endpoint
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.drag_connection_closed))?;
        let hold = if endpoint.shared.ready.load(Ordering::Acquire) {
            Some(input.hold_drag(owner)?)
        } else {
            None
        };
        let current = hold
            .clone()
            .map(|hold| Arc::new(move || hold.current()) as Arc<dyn Fn() -> bool + Send + Sync>);
        let resume = hold.clone().map(|hold| {
            Arc::new(move |point: Point, left| hold.resume(point.screen, point.x, point.y, left))
                as Arc<dyn Fn(Point, bool) -> bool + Send + Sync>
        });
        let backend = self.backend.clone();
        let wake_input = input.clone();
        let release = Arc::new(move || {
            if let Some(hold) = &hold {
                hold.cancel();
            } else {
                input.pause_owner(owner);
                input.repaint();
            }
        });
        let ticket = endpoint.probe(
            point,
            ReleaseSource {
                release: Some(release),
                resume,
                current,
                wake: Some(Arc::new(move || {
                    backend.wake_viewer(owner);
                    wake_input.repaint();
                })),
            },
        )?;
        binding.reverse_owner = Some(owner);
        binding.active = Arc::downgrade(&ticket);
        binding.reverse.push((owner, ticket));
        Ok(())
    }
    pub fn take_reverse(&self, owner: u64) -> Vec<Arc<Ticket<B>>> {
        let mut binding = lock(&self.binding);
        let mut result = Vec::new();
        binding.reverse.retain(|(window, ticket)| {
            if *window == owner {
                result.push(ticket.clone());
                false
            } else {
                true
            }
        });
        result
    }
    pub fn interactive(&self) -> bool {
        self.pointer_owner.load(Ordering::Acquire) != 0
    }
    pub fn returning(&self, identity: Identity, owner: u64) -> Option<Arc<Ticket<B>>> {
        let binding = lock(&self.binding);
        let endpoint = binding.endpoint.as_ref()?;
        if binding.reverse_owner != Some(owner) {
            return None;
        }
        if !endpoint.available() || !endpoint.shared.ready.load(Ordering::Acquire) {
            return None;
        }
        binding.active.upgrade().filter(|ticket| {
            ticket.token == identity.token
                && ticket.id == identity.drag
                && ticket.id == self.pointer_owner.load(Ordering::Acquire)
                && ticket.snapshot().stage == Stage::Dragging
        })
    }
    pub fn cancel_gesture(&self, preparing_only: bool) {
        let binding = lock(&self.binding);
        if let Some(ticket) = binding.active.upgrade()
            && ticket.id == self.pointer_owner.load(Ordering::Acquire)
            && (!preparing_only || ticket.snapshot().stage == Stage::Preparing)
        {
            ticket.cancel();
        }
    }
    pub fn available(&self) -> bool {
        let binding = lock(&self.binding);
        binding.error.is_none()
            && binding.endpoint.as_ref().is_some_and(Endpoint::available)
            && [&binding.text, &binding.file]
                .iter()
                .all(|c| c.upgrade().is_some_and(|c| c.is_open()))
    }
    pub fn begin(&self, paths: Vec<PathBuf>, point: Point) -> Result<Arc<Ticket<B>>> {
        ensure!(self.available(), "{}", t().features.drag_native_not_ready);
        let mut binding = lock(&self.binding);
        let ticket = binding
            .endpoint
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}", t().features.drag_connection_closed))?
            .begin(paths, point)?;
        binding.reverse_owner = None;
        binding.active = Arc::downgrade(&ticket);
        Ok(ticket)
    }
}
fn fail<B: Backend>(state: &Weak<Mutex<Binding<B>>>, endpoint: &Endpoint<B>, error: String) {
    endpoint.enable(false);
    if let Some(state) = state.upgrade() {
        lock(&state).error = Some(error);
    }
}
async fn write<B: Backend>(
    channel: Channel,
    mut input: mpsc::Receiver<Vec<u8>>,
    state: Weak<Mutex<Binding<B>>>,
    endpoint: Endpoint<B>,
) {
    let stop = endpoint.stop_token();
    loop {
        let data = tokio::select! {
            _ = stop.cancelled() => break,
            packet = input.recv() => match packet {
                Some(data) => data,
                None => break,
            },
        };
        let result = crate::transport::outbox::send_while(&channel, Bytes::from(data), || {
            !stop.is_cancelled()
        })
        .await;
        if result.is_err() {
            fail(&state, &endpoint, t().features.drag_send_failed.into());
            break;
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn only_the_current_session_channel_can_deliver_drag_commands() -> Result<()> {
    use super::tests::viewer_backend;
    use crate::protocol::peer::{self, FrameType, channel};
    use anyhow::Context;
    use farwing_net::rtc::controller::ControllerPeer;

    let controller = Controller::new(viewer_backend());
    let first = ControllerPeer::loopback().await?;
    let second = ControllerPeer::loopback().await?;
    let bind = async |peer: &ControllerPeer| -> Result<farwing_net::channel::Channel> {
        let channels = peer.core().open_channels().await?;
        for channel in &channels {
            controller.bind(channel);
        }
        channels
            .into_iter()
            .find(|ch| ch.label() == channel::SESSION)
            .context("missing session")
    };
    // Only a live binding reaches the decoder and rejects an invalid packet.
    let malformed = bytes::Bytes::from(peer::frame(FrameType::Drag, &[]));
    let deliver =
        |channel| controller.receive(AppFrame::Drag { bulk: false }, &malformed, Some(channel));
    let old = bind(&first).await?;
    assert!(deliver(&old).is_err());
    let current = bind(&second).await?;
    assert!(deliver(&old).is_ok());
    controller.closed(Some(&old));
    assert!(deliver(&current).is_err());
    // This test binds real channels without running ICE. Start a handoff and
    // close the channel before the actor gets its first chance to process it.
    controller.enable(true);
    let endpoint = lock(&controller.binding).endpoint.clone().unwrap();
    endpoint.shared.token.store(1, Ordering::Release);
    endpoint.shared.ready.store(true, Ordering::Release);
    endpoint.shared.peer_enabled.store(true, Ordering::Release);
    let ticket = endpoint.probe(
        Point::default(),
        ReleaseSource {
            release: None,
            resume: None,
            current: None,
            wake: None,
        },
    )?;
    assert!(controller.interactive() && controller.handoff_pending());
    controller.closed(Some(&current));
    assert!(!controller.interactive() && !controller.handoff_pending());
    assert_eq!(ticket.snapshot().stage, Stage::Cancelled);
    assert!(deliver(&current).is_ok());
    first.core().close().await?;
    second.core().close().await?;
    Ok(())
}
