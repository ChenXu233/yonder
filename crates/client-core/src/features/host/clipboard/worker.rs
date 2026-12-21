//! A bounded, revision-aware bridge between one session and the user worker.
use super::super::lock;
use super::{HostPolicy, INBOX, Outbound, Policy, Settings, Status};
use crate::i18n::t;
use anyhow::Result;
use std::sync::{Arc, Mutex, mpsc};
use tokio::sync::mpsc as output;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Shared {
    policy: Mutex<Policy>,
    status: Mutex<Status>,
}

pub struct Queue {
    shared: Arc<Shared>,
    input: mpsc::SyncSender<Outbound>,
    output: tokio::sync::Mutex<output::Receiver<Outbound>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

pub struct Worker {
    shared: Arc<Shared>,
    incoming: mpsc::Receiver<Outbound>,
    outgoing: output::Sender<Outbound>,
}

pub enum Wait {
    Output,
    Idle,
}

impl Queue {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> (Self, Worker) {
        let shared = Arc::new(Shared::default());
        let (input, incoming) = mpsc::sync_channel(INBOX);
        let (outgoing, output) = output::channel(32);
        (
            Self {
                shared: shared.clone(),
                input,
                output: tokio::sync::Mutex::new(output),
                wake,
            },
            Worker {
                shared,
                incoming,
                outgoing,
            },
        )
    }

    pub fn policy(&self, settings: Settings, pull: Settings, drag: HostPolicy) {
        let mut policy = lock(&self.shared.policy);
        if policy.update(settings, pull, drag) {
            (self.wake)();
        }
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    pub fn receive(&self, data: Vec<u8>) -> Result<()> {
        let policy = lock(&self.shared.policy);
        self.input
            .try_send(policy.incoming(data))
            .map_err(|_| anyhow::anyhow!("{}", t().features.clipboard_ole_queue_full))?;
        (self.wake)();
        Ok(())
    }

    pub async fn next(&self) -> Option<Outbound> {
        let mut output = self.output.lock().await;
        while let Some(packet) = output.recv().await {
            (self.wake)();
            if lock(&self.shared.policy).current(&packet) {
                return Some(packet);
            }
        }
        None
    }
}

impl Worker {
    pub fn failed(&self, error: anyhow::Error) {
        *lock(&self.shared.status) = Status {
            error: Some(error.to_string()),
            ..Default::default()
        };
    }

    /// The application owns the user context and its wake mechanism. Waiting
    /// for space in the outgoing queue must not poll an idle remote agent.
    pub fn run<T>(
        &self,
        stop: &CancellationToken,
        context: &mut T,
        mut exchange: impl FnMut(&mut T, Policy, Option<Vec<u8>>) -> Result<(Status, Option<Outbound>)>,
        wait: impl Fn(&T, Wait) -> Result<()>,
    ) -> Result<()> {
        while !stop.is_cancelled() {
            let pending = match self.incoming.try_recv() {
                Ok(v) => Some(v),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => break,
            };
            let had_input = pending.is_some();
            let policy = lock(&self.shared.policy).clone();
            let input = pending.and_then(|p| policy.accept(p));
            let (status, packet) = exchange(context, policy, input)?;
            *lock(&self.shared.status) = status;
            if let Some(mut packet) = packet {
                while !stop.is_cancelled() {
                    match self.outgoing.try_send(packet) {
                        Ok(()) => break,
                        Err(output::error::TrySendError::Full(value)) => {
                            packet = value;
                            wait(context, Wait::Output)?;
                        }
                        Err(_) => anyhow::bail!("{}", t().features.clipboard_network_send_closed),
                    }
                }
            } else if !had_input {
                wait(context, Wait::Idle)?;
            }
        }
        Ok(())
    }
}
