//! Run the FILE engine on the user-session worker. Its runtime and wake
//! signal are supplied by the application.
use super::{Engine, Failure, MAX_FRAME, Packet, Store, code, notices, reject};
use crate::i18n::t;
use anyhow::{Result, ensure};
use std::sync::Arc;
use tokio::{runtime::Runtime, sync::mpsc};

pub const BATCH: usize = 16;
const BATCH_BYTES: usize = 1024 * 1024;

pub struct Local<S: Store> {
    journal: notices::Journal,
    scope: String,
    open: fn(&str) -> Result<S>,
    revision: u64,
    engine: Option<Engine<S>>,
    /// Moves the engine's frames to `rx` and wakes the worker.
    forward: Option<tokio::task::JoinHandle<()>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    tx: mpsc::Sender<Packet>,
    rx: mpsc::Receiver<Packet>,
    runtime: Runtime,
}

impl<S: Store> Local<S> {
    /// Own and drop this value outside an async context.
    pub fn new(
        scope: String,
        open: fn(&str) -> Result<S>,
        runtime: Runtime,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (tx, rx) = mpsc::channel(32);
        Self {
            journal: Default::default(),
            scope,
            open,
            revision: 0,
            engine: None,
            forward: None,
            wake,
            tx,
            rx,
            runtime,
        }
    }

    /// Apply permission changes before accepting frames. Only a revoked
    /// transfer needs a refusal; closing the connection needs no response.
    pub fn exchange(
        &mut self,
        scope: &str,
        revision: u64,
        enabled: bool,
        close: bool,
        input: Vec<Vec<u8>>,
    ) -> Result<(Vec<Packet>, Vec<notices::Notice>)> {
        ensure!(
            scope == self.scope && input.len() <= BATCH,
            "{}",
            t().features.transfer_agent_request_invalid
        );
        if (!enabled || close || revision != self.revision) && self.engine.is_some() {
            let engine = self.engine.take().unwrap();
            let denied = if close { Vec::new() } else { engine.revoked() };
            self.runtime.block_on(engine.close());
            // Nothing of the closed engine may follow.
            if let Some(forward) = self.forward.take() {
                forward.abort();
                let _ = self.runtime.block_on(forward);
            }
            while self.rx.try_recv().is_ok() {}
            for packet in denied {
                self.tx.try_send(packet)?;
            }
        }
        self.revision = revision;
        if enabled && !close && self.engine.is_none() {
            let (output, mut frames) = mpsc::channel(32);
            let (tx, wake) = (self.tx.clone(), self.wake.clone());
            self.forward = Some(self.runtime.spawn(async move {
                while let Some(packet) = frames.recv().await {
                    if tx.send(packet).await.is_err() {
                        break;
                    }
                    wake();
                }
            }));
            self.engine = Some(Engine::new(
                (self.open)(&self.scope)?,
                output,
                self.journal.clone(),
            ));
        }
        let mut packets = Vec::new();
        for packet in input {
            ensure!(
                packet.len() <= MAX_FRAME,
                "{}",
                t().features.transfer_agent_message_too_large
            );
            let rejected = if let Some(engine) = &mut self.engine {
                match self.runtime.block_on(engine.receive(&packet)) {
                    Ok(()) => None,
                    Err(error) => {
                        tracing::warn!(error = %format!("{error:#}"), "host file request rejected");
                        Some(S::failure(&error))
                    }
                }
            } else {
                Some(Failure::new(
                    code::DENIED,
                    t().features.transfer_permission_off,
                ))
            };
            if let Some(failure) = rejected {
                // A business rejection belongs to this request, not the user
                // executor. Replies have bounded space independent of a busy
                // transfer's output queue; unrelated tasks continue running.
                packets.extend(reject(&packet, &failure));
            }
        }
        let mut bytes = packets.iter().map(|p| p.data.len()).sum::<usize>();
        while packets.len() < BATCH && bytes < BATCH_BYTES {
            match self.rx.try_recv() {
                Ok(p) => {
                    bytes += p.data.len();
                    packets.push(p);
                }
                Err(_) => break,
            }
        }
        Ok((packets, self.journal.take()))
    }
    pub fn close(mut self) -> Vec<notices::Notice> {
        self.stop();
        self.journal.take()
    }
    fn stop(&mut self) {
        if let Some(engine) = self.engine.take() {
            self.runtime.block_on(engine.close());
        }
    }
}

impl<S: Store> Drop for Local<S> {
    fn drop(&mut self) {
        self.stop();
    }
}
