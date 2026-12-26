//! Clipboard permission and channel ownership (CLIPBOARD v2 on the session
//! channel, its `TRANSFER`/`FLOW` and native drag data on the bulk channel).
//! Native work never runs on media/input threads.
mod local;
mod policy;
#[cfg(test)]
mod tests;
mod worker;
use crate::features::drag_drop::HostPolicy;
use crate::i18n::t;
use crate::session::host::peer::ReportRoutes;
use anyhow::Result;
use farwing_net::channel::{Channel, WeakChannel};
pub use local::Local;
pub use policy::{Outbound, Policy};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
pub use worker::{Queue, Wait, Worker};

pub use super::access::ClipboardSettings as Settings;

pub trait Access: Clone + Send + Sync + 'static {
    type Backend: Backend;
    fn requested(&self) -> bool;
    fn clipboard_settings(&self) -> Settings;
    fn clipboard_pull(&self) -> Settings;
    fn file_access(&self) -> bool;
    fn clipboard_status(&self, status: Status);
}

/// The user-session implementation owns the clipboard and any drag operations.
/// A fresh instance belongs to exactly one session-channel binding.
pub trait Backend: Send + Sync + Sized + 'static {
    fn new(stop: CancellationToken) -> impl Future<Output = Result<Self>> + Send;
    fn policy(&self, settings: Settings, pull: Settings, drag: HostPolicy);
    fn status(&self) -> Status;
    fn receive(&self, data: Vec<u8>) -> Result<()>;
    fn next(&self) -> impl Future<Output = Option<Outbound>> + Send;
    fn close(self) -> impl Future<Output = ()> + Send;
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Status {
    pub active: bool,
    pub files: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub dragging: bool,
}

#[derive(Clone, Default)]
pub struct Receiver(Arc<Mutex<Inbox>>);
#[derive(Default)]
struct Inbox {
    generation: u64,
    channel: Option<u16>,
    attached: WeakChannel,
    retries: u8,
    retry_at: Option<Instant>,
    sender: Option<mpsc::Sender<Vec<u8>>>,
    receiver: Option<mpsc::Receiver<Vec<u8>>>,
    token: u64,
    file: WeakChannel,
}
/// Frames queued towards the clipboard backend. A stream's sender stays
/// within the credit it was granted, so a full window of chunks fits.
pub const INBOX: usize = 2048;

impl Inbox {
    fn new_queue(&mut self) {
        let (sender, receiver) = mpsc::channel(INBOX);
        self.token = (uuid::Uuid::new_v4().as_u128() as u64).max(1);
        self.sender = Some(sender);
        self.receiver = Some(receiver);
    }

    fn attach(
        &mut self,
        channel: &Channel,
        now: Instant,
    ) -> Option<(u64, mpsc::Receiver<Vec<u8>>)> {
        if self.channel != Some(channel.id()) {
            return None;
        }
        let same = self.attached.ptr_eq(&channel.downgrade());
        if let Some(deadline) = self.retry_at {
            if !same || now < deadline {
                return None;
            }
            // Ingress retains the binding generation. Discard all pre-failure
            // operations and issue a fresh drag token for the new backend.
            self.retry_at = None;
            self.new_queue();
            tracing::info!(attempt = self.retries, "restarting host clipboard backend");
        } else if same {
            // bind() prepares the next queue before on_open replaces the route.
            return None;
        }
        let rx = self.receiver.take()?;
        self.attached = channel.downgrade();
        Some((self.generation, rx))
    }

    fn failed(&mut self, generation: u64, started: Instant, now: Instant) -> bool {
        if self.generation != generation {
            return false;
        }
        self.sender = None;
        if now.duration_since(started) >= Duration::from_secs(30) {
            self.retries = 0;
        }
        if self.retries < 3 {
            self.retries += 1;
            self.retry_at = Some(now + Duration::from_secs(1));
        }
        true
    }
}

impl Receiver {
    /// Negotiated capability, independent of the initial audio/file/view purpose.
    pub fn bind_file(&self, channel: &Channel) {
        super::lock(&self.0).file = channel.downgrade();
    }
    pub fn close_file(&self, channel: &Channel) {
        let mut s = super::lock(&self.0);
        if s.file.ptr_eq(&channel.downgrade()) {
            s.file = Default::default();
        }
    }
    /// Bulk channel: `TRANSFER`/`FLOW` of clipboard and drag streams.
    pub fn receive_bulk(&self, channel: &Channel, bytes: &[u8]) -> Result<()> {
        let s = super::lock(&self.0);
        if s.file.ptr_eq(&channel.downgrade())
            && let Some(sender) = &s.sender
        {
            sender
                .try_send(bytes.to_vec())
                .map_err(|_| anyhow::anyhow!("{}", t().features.clipboard_data_queue_full))?;
        }
        Ok(())
    }
    pub fn bind(&self, channel: u16) -> u64 {
        let mut state = super::lock(&self.0);
        state.generation = state.generation.wrapping_add(1);
        state.channel = Some(channel);
        state.retries = 0;
        state.retry_at = None;
        state.new_queue();
        state.generation
    }
    /// Session channel: `CLIPBOARD` and `DRAG` frames.
    pub fn receive(&self, generation: u64, bytes: &[u8]) -> Result<()> {
        let state = super::lock(&self.0);
        if state.generation != generation {
            return Ok(());
        }
        if let Some(sender) = state.sender.as_ref() {
            sender
                .try_send(bytes.to_vec())
                .map_err(|_| anyhow::anyhow!("{}", t().features.clipboard_receive_queue_full))?;
        }
        Ok(())
    }
}

/// A backend exists only for the current TEXT binding; old queues never migrate to a new channel.
pub async fn run(
    receiver: Receiver,
    mut routes: tokio::sync::watch::Receiver<ReportRoutes>,
    lease: impl Access,
    connected: Arc<AtomicBool>,
    cancel: CancellationToken,
    input: super::input::Receiver,
    screens: impl Fn() -> (Vec<crate::media::capture::Screen>, bool) + Send + Sync + 'static,
) {
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    while !cancel.is_cancelled() && lease.requested() {
        let started = Instant::now();
        let channel = routes.borrow().text.as_ref().and_then(WeakChannel::upgrade);
        let next = channel.and_then(|channel| {
            let inbox = super::lock(&receiver.0).attach(&channel, started)?;
            Some((channel, inbox))
        });
        let Some((channel, inbox)) = next else {
            tokio::select! {
                _ = cancel.cancelled() => break,
                changed = routes.changed() => if changed.is_err() { break; },
                _ = tick.tick() => {}
            }
            continue;
        };
        let generation = inbox.0;
        if let Err(error) = binding(
            &receiver,
            &mut routes,
            &lease,
            &connected,
            &cancel,
            channel,
            inbox,
            &input,
            &screens,
        )
        .await
        {
            if !super::lock(&receiver.0).failed(generation, started, Instant::now()) {
                continue;
            }
            tracing::warn!(%error, "host clipboard binding stopped");
            lease.clipboard_status(Status {
                error: Some(error.to_string()),
                ..Default::default()
            });
        }
    }
    super::lock(&receiver.0).sender.take();
    input.drag_pointer(false);
    lease.clipboard_status(Status::default());
}

async fn binding<L: Access>(
    receiver: &Receiver,
    routes: &mut tokio::sync::watch::Receiver<ReportRoutes>,
    lease: &L,
    connected: &Arc<AtomicBool>,
    cancel: &CancellationToken,
    channel: Channel,
    (generation, mut rx): (u64, mpsc::Receiver<Vec<u8>>),
    input: &super::input::Receiver,
    screens: &impl Fn() -> (Vec<crate::media::capture::Screen>, bool),
) -> Result<()> {
    let stop = cancel.child_token();
    let _stop_guard = stop.clone().drop_guard();
    let backend = L::Backend::new(stop.clone()).await?;
    let (bulk_tx, bulk_rx) = mpsc::channel(64);
    let (fault_tx, mut faults) = mpsc::channel(1);
    let bulk_receiver = receiver.clone();
    let bulk_lease = lease.clone();
    let bulk_stop = stop.clone();
    let bulk_worker = tokio::spawn(async move {
        bulk(bulk_receiver, bulk_lease, bulk_stop, bulk_rx, fault_tx).await;
    });
    let mut native_failed = false;
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut permission = None;
    let mut native_permission = None;
    let result = async {
        loop {
            if cancel.is_cancelled() || !lease.requested() { break; }
            if !routes.borrow().text.as_ref().is_some_and(|c| c.ptr_eq(&channel.downgrade())) { break; }
            let level = routes.borrow().clipboard;
            let online = level >= 1 && connected.load(Ordering::Acquire);
            // Automatic sync: the controller (§4.2); manual `Pull`: any
            // participant holding `clipboard`.
            let settings = lease.clipboard_settings();
            let policy = Settings {
                enabled: settings.enabled && online,
                files: settings.files && level >= 2,
            };
            let pulling = lease.clipboard_pull();
            let pull = Settings {
                enabled: pulling.enabled && online,
                files: pulling.files && level >= 2,
            };
            let (current_screens, viewing) = screens();
            let native = {
                let s = super::lock(&receiver.0);
                if s.generation != generation { break; }
                crate::features::drag_drop::HostPolicy {
                    token: s.token,
                    enabled: viewing && !native_failed && lease.file_access() && connected.load(Ordering::Acquire)
                        && s.file.upgrade().is_some_and(|c| c.is_open()),
                    screens: current_screens,
                }
            };
            if native_permission != Some(native.enabled) {
                tracing::info!(enabled=native.enabled, capability=native.token!=0, viewing, "native file drag availability changed");
                native_permission=Some(native.enabled);
            }
            backend.policy(policy, pull, native);
            let files = (policy.files && policy.enabled) || (pull.files && pull.enabled);
            if permission != Some(files) {
                crate::transport::outbox::send(&channel, bytes::Bytes::from(crate::features::stream_control::publisher::clipboard_permission(files))).await?;
                permission = Some(files);
            }
            let status = backend.status();
            input.drag_pointer(status.dragging);
            lease.clipboard_status(status);
            tokio::select! {
                _=cancel.cancelled()=>break,
                changed=routes.changed()=>if changed.is_err() {break;},
                _=tick.tick()=>{},
                error=faults.recv(), if !native_failed=>{
                    if let Some(error)=error {tracing::warn!(%error,"native drag FILE output failed");}
                    native_failed=true;
                },
                message=rx.recv()=>{
                    let Some(message)=message else {break;};
                    backend.receive(message)?;
                },
                packet=backend.next()=>{
                    let Some(packet)=packet else { anyhow::bail!(backend.status().error.unwrap_or_else(|| t().features.clipboard_user_session_ended.into())); };
                    // The user agent publishes pointer ownership before its
                    // handoff reply. Apply it before the peer can resume input.
                    input.drag_pointer(backend.status().dragging);
                    // Finish each SCTP enqueue, then observe cancellation; never tear a reliable message in half.
                    if packet.bulk {
                        // Stream data is credit-limited; wait for the bulk writer.
                        if bulk_tx.send(packet).await.is_err() { native_failed=true; }
                    } else {
                        crate::transport::outbox::send(&channel, bytes::Bytes::from(packet.data)).await?;
                    }
                },
            }
        }
        Ok(())
    }.await;
    {
        let mut state = super::lock(&receiver.0);
        if state.generation == generation {
            state.sender.take();
        }
    }
    stop.cancel();
    input.drag_pointer(false);
    let _ = bulk_worker.await;
    backend.close().await;
    result
}

/// Writes clipboard and drag stream data on the bulk channel through its
/// shared writer gate.
async fn bulk(
    receiver: Receiver,
    lease: impl Access,
    stop: CancellationToken,
    mut input: mpsc::Receiver<Outbound>,
    errors: mpsc::Sender<String>,
) {
    loop {
        let packet = tokio::select! { _=stop.cancelled()=>break, p=input.recv()=>match p{Some(p)=>p,None=>break} };
        let current = || {
            let state = super::lock(&receiver.0);
            lease.requested()
                && !stop.is_cancelled()
                && (!packet.native || (state.token == packet.revision && lease.file_access()))
        };
        if !current() {
            continue;
        }
        let channel = super::lock(&receiver.0).file.upgrade();
        let result = match channel {
            Some(channel) => {
                crate::transport::outbox::send_while(
                    &channel,
                    bytes::Bytes::from(packet.data),
                    current,
                )
                .await
            }
            None => Err(anyhow::anyhow!(
                "{}",
                t().features.clipboard_data_channel_closed
            )),
        };
        if let Err(error) = result {
            if current() {
                tracing::warn!(%error, native = packet.native, "clipboard bulk send failed");
                let _ = errors.try_send(if packet.native {
                    t().features.clipboard_drag_send_failed.into()
                } else {
                    t().features.clipboard_data_send_failed.into()
                });
                break;
            }
        }
    }
}
