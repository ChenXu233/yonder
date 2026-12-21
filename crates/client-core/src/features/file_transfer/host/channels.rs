//! FILE v2 admission and session/bulk channel ownership for the
//! ordinary-user executor. Frames pass through unchanged in both directions.
use super::super::lock;
use super::{Capabilities, Packet, is_failure, notices};
use crate::i18n::t;
use anyhow::{Result, ensure};
use farwing_net::channel::{Channel, WeakChannel};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Status {
    pub active: bool,
    pub error: Option<String>,
}

/// Keep the executor in the signed-in user's security context. Policy
/// revisions travel with every input and output, including across IPC.
pub trait Executor: Sized + Send + 'static {
    fn open(scope: String, stop: CancellationToken) -> Result<Self>;
    fn policy(&self, enabled: bool, capabilities: Capabilities) -> u64;
    fn input(&self) -> mpsc::Sender<(u64, Vec<u8>)>;
    fn notify(&self);
    fn output(&mut self) -> &mut mpsc::Receiver<(u64, Packet)>;
    fn notices(&self) -> Vec<notices::Notice>;
    fn status(&self, enabled: bool) -> Status;
    fn close(self) -> impl Future<Output = Vec<notices::Notice>> + Send;
}

pub trait Access: Send + Sync + 'static {
    type Executor: Executor;
    fn requested(&self) -> bool;
    fn file_access(&self) -> bool;
    fn file_status(&self, status: Status);
    fn file_notices(&self, updates: Vec<notices::Notice>);
}

#[derive(Default)]
struct State {
    capabilities: Capabilities,
    channels: HashMap<String, WeakChannel>,
    generation: u64,
    incoming: Option<mpsc::Sender<(u64, Vec<u8>)>>,
    receiver: Option<mpsc::Receiver<(u64, Vec<u8>)>>,
}
#[derive(Clone)]
pub struct Receiver(Arc<Mutex<State>>);
impl Default for Receiver {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self(Arc::new(Mutex::new(State {
            incoming: Some(tx),
            receiver: Some(rx),
            ..Default::default()
        })))
    }
}
impl Receiver {
    pub fn capabilities(&self, capabilities: Capabilities) {
        let mut state = lock(&self.0);
        if state.capabilities != capabilities {
            tracing::debug!(
                files = capabilities.files,
                "host file capabilities negotiated"
            );
            state.capabilities = capabilities;
        }
    }
    pub fn bind(&self, channel: &Channel) {
        let mut s = lock(&self.0);
        if s.channels
            .get(channel.label())
            .is_some_and(|old| !old.ptr_eq(&channel.downgrade()))
        {
            s.generation = s.generation.wrapping_add(1);
        }
        s.channels
            .insert(channel.label().to_owned(), channel.downgrade());
    }
    pub fn close(&self, channel: &Channel) {
        let mut s = lock(&self.0);
        if s.channels
            .get(channel.label())
            .is_some_and(|old| old.ptr_eq(&channel.downgrade()))
        {
            s.channels.remove(channel.label());
            s.generation = s.generation.wrapping_add(1);
        }
    }
    pub async fn receive(&self, channel: &Channel, bytes: &[u8]) -> Result<()> {
        let delivery = {
            let s = lock(&self.0);
            if !s
                .channels
                .get(channel.label())
                .is_some_and(|old| old.ptr_eq(&channel.downgrade()))
            {
                return Ok(());
            }
            s.incoming.clone().map(|tx| (tx, s.generation))
        };
        if let Some((tx, generation)) = delivery {
            tx.send((generation, bytes.to_vec()))
                .await
                .map_err(|_| anyhow::anyhow!(t().features.host_file_queue_closed))?;
        }
        Ok(())
    }
}
pub async fn run<L: Access>(
    receiver: Receiver,
    lease: L,
    connected: Arc<AtomicBool>,
    cancel: CancellationToken,
    scope: String,
) {
    let mut input = lock(&receiver.0)
        .receiver
        .take()
        .expect("file receiver has one owner");
    let mut backend: Option<(u64, L::Executor)> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(25));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pending: Option<(u64, Vec<u8>)> = None;
    loop {
        if cancel.is_cancelled() || !lease.requested() {
            break;
        }
        let (generation, text_ready, file_ready) = {
            let s = lock(&receiver.0);
            let open = |name| {
                s.channels
                    .get(name)
                    .and_then(WeakChannel::upgrade)
                    .is_some_and(|c| c.is_open())
            };
            (
                s.generation,
                open(crate::protocol::peer::channel::SESSION),
                open(crate::protocol::peer::channel::BULK),
            )
        };
        let ready = text_ready && file_ready;
        if backend
            .as_ref()
            .is_some_and(|(g, _)| *g != generation || !ready)
        {
            lease.file_notices(backend.take().unwrap().1.close().await);
            pending = None;
        }
        if backend.is_none() && ready && pending.is_some() {
            match L::Executor::open(scope.clone(), cancel.child_token()) {
                Ok(created) => backend = Some((generation, created)),
                Err(error) => {
                    lease.file_status(Status {
                        active: false,
                        error: Some(error.to_string()),
                    });
                    break;
                }
            }
        }
        let allowed = lease.file_access() && connected.load(Ordering::Acquire);
        let revision = backend.as_ref().map_or(0, |(_, b)| {
            b.policy(allowed, lock(&receiver.0).capabilities)
        });
        let sender = backend.as_ref().map(|(_, b)| b.input());
        if let Some((_, b)) = &backend {
            lease.file_notices(b.notices());
            lease.file_status(b.status(allowed));
        }

        tokio::select! {
            _=cancel.cancelled()=>break,
            _=tick.tick()=>{},
            packet=input.recv(), if pending.is_none() && text_ready=>{
                let Some((g,packet))=packet else{break};
                if g != generation {continue;}
                pending=Some((if backend.is_some(){revision}else{u64::MAX},packet));
            },
            permit=async{match &sender{Some(tx)=>tx.reserve().await,None=>std::future::pending().await}}, if pending.is_some()=>{
                let Ok(permit)=permit else{break};
                let packet=pending.take().unwrap();
                if packet.0==revision||packet.0==u64::MAX{
                    permit.send((revision,packet.1));
                    if let Some((_,b))=&backend{b.notify();}
                }
            },
            packet=async{match &mut backend{Some((_,b))=>b.output().recv().await,None=>std::future::pending().await}}=>{
                if let Some((packet_revision,packet))=packet {
                    if packet_revision!=revision {continue;}
                    if let Err(e)=send(&receiver,generation,packet,&cancel,&lease).await{lease.file_status(Status{active:false,error:Some(e.to_string())});break;}
                } else {break;}
            }
        }
    }
    if let Some((_, b)) = backend {
        lease.file_notices(b.close().await);
    }
    lock(&receiver.0).incoming = None;
    lease.file_status(Status::default());
}
async fn send(
    receiver: &Receiver,
    generation: u64,
    packet: Packet,
    cancel: &CancellationToken,
    lease: &impl Access,
) -> Result<()> {
    let rejection = is_failure(&packet);
    if !lease.requested() || (!lease.file_access() && !rejection) {
        return Ok(());
    }
    let channel = {
        let s = lock(&receiver.0);
        ensure!(
            s.generation == generation,
            "{}",
            t().features.host_file_channel_replaced
        );
        s.channels
            .get(if packet.bulk {
                crate::protocol::peer::channel::BULK
            } else {
                crate::protocol::peer::channel::SESSION
            })
            .and_then(WeakChannel::upgrade)
            .ok_or_else(|| anyhow::anyhow!(t().features.host_file_channel_closed))?
    };
    let permitted = || lease.requested() && (lease.file_access() || rejection);
    // Both channels go through their outboxes: file data shares the bulk
    // one with clipboard, drag and diagnostics data.
    let current =
        || permitted() && !cancel.is_cancelled() && lock(&receiver.0).generation == generation;
    if !current() {
        return Ok(());
    }
    crate::transport::outbox::send_while(&channel, bytes::Bytes::from(packet.data), current).await
}
