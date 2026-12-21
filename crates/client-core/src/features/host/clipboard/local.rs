//! The clipboard exchange and the independent private drag exchange share a
//! bounded output queue on the user-session thread.
use super::{
    Outbound, Policy, Status,
    policy::{is_drag, snapshot},
};
use crate::features::{
    clipboard::Clipboard,
    drag_drop::{Backend, Endpoint, Role},
};
use crate::i18n::t;
use anyhow::Result;
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

struct Drag<B: Backend> {
    endpoint: Endpoint<B>,
    output: tokio::sync::mpsc::Receiver<crate::features::drag_drop::Outgoing>,
}
pub struct Local<B: Backend> {
    backend: B,
    wake: Arc<dyn Fn() + Send + Sync>,
    clipboard: Clipboard,
    drag: std::cell::RefCell<Option<Drag<B>>>,
    prefer_drag: std::cell::Cell<bool>,
    policy: Arc<Mutex<Policy>>,
    output: mpsc::Receiver<(u64, u64, Vec<u8>)>,
    _runtime: tokio::runtime::Runtime,
    sender: tokio::task::JoinHandle<()>,
    checked: std::cell::Cell<Option<std::time::Instant>>,
}

impl<B: Backend> Local<B> {
    /// The worker owns the runtime and drops it outside any asynchronous context.
    pub fn new(
        backend: B,
        clipboard: Clipboard,
        runtime: tokio::runtime::Runtime,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let policy = Arc::new(Mutex::new(Policy::default()));
        let state = policy.clone();
        let (send, output) = mpsc::sync_channel(256);
        let sent = wake.clone();
        let future = clipboard.sender(move |epoch, packet| {
            let revision = super::super::lock(&state).revision;
            let send = send.clone();
            let sent = sent.clone();
            async move {
                // Stream chunks are produced faster than the worker forwards
                // them; wait for room instead of failing.
                let mut item = (revision, epoch, packet);
                loop {
                    match send.try_send(item) {
                        Ok(()) => break,
                        Err(mpsc::TrySendError::Full(value)) => {
                            item = value;
                            sent();
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => {
                            anyhow::bail!("{}", t().features.clipboard_send_queue_closed)
                        }
                    }
                }
                sent();
                Ok(())
            }
        });
        let sender = runtime.spawn(future);
        Self {
            backend,
            wake,
            clipboard,
            drag: Default::default(),
            prefer_drag: std::cell::Cell::new(false),
            policy,
            output,
            _runtime: runtime,
            sender,
            checked: std::cell::Cell::new(None),
        }
    }
    pub fn exchange(
        &self,
        policy: Policy,
        input: Option<&[u8]>,
    ) -> Result<(Status, Option<Outbound>)> {
        self.update(policy)?;
        if let Some(packet) = input {
            self.receive(packet)?;
        }
        let packet = self.packet();
        Ok((self.status(), packet))
    }

    pub fn update(&self, policy: Policy) -> Result<()> {
        let old = super::super::lock(&self.policy).clone();
        let changed = old.sync_changed(&policy);
        let drag_changed = old.drag != policy.drag;
        if !changed
            && !drag_changed
            && self
                .checked
                .get()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return Ok(());
        }
        self.checked.set(Some(std::time::Instant::now()));
        if changed {
            self.clipboard.suspend();
        }
        *super::super::lock(&self.policy) = policy.clone();
        let desktop = self.backend.desktop_available();
        if policy.drag.token != 0 && self.drag.borrow().is_none() {
            let _runtime = self._runtime.enter();
            let (endpoint, output) = Endpoint::new(Role::Host, self.backend.clone());
            endpoint.on_output(self.wake.clone());
            *self.drag.borrow_mut() = Some(Drag { endpoint, output });
        }
        if let Some(drag) = self.drag.borrow().as_ref() {
            drag.endpoint.host_policy(
                policy.drag.token,
                policy.drag.enabled && desktop,
                policy.drag.screens.clone(),
            );
        }
        policy.apply(&self.clipboard, desktop)
    }
    pub fn receive(&self, packet: &[u8]) -> Result<()> {
        if is_drag(packet) {
            if let Some(drag) = self.drag.borrow().as_ref() {
                if let Err(error) = drag.endpoint.receive(packet) {
                    tracing::warn!(%error,"native drag receiver disabled");
                    drag.endpoint.enable(false);
                }
            }
        } else {
            self.clipboard.receive(packet)?;
        }
        Ok(())
    }
    pub fn status(&self) -> Status {
        let mut status = snapshot(&self.clipboard);
        status.dragging |= self
            .drag
            .borrow()
            .as_ref()
            .is_some_and(|d| d.endpoint.pointer_owned());
        status
    }
    pub fn packet(&self) -> Option<Outbound> {
        let policy = super::super::lock(&self.policy).clone();
        let native = || {
            let mut drag = self.drag.borrow_mut();
            let drag = drag.as_mut()?;
            while let Ok(packet) = drag.output.try_recv() {
                let packet = Outbound {
                    revision: packet.token,
                    native: true,
                    bulk: packet.bulk,
                    data: packet.data,
                };
                if policy.current(&packet) {
                    return Some(packet);
                }
            }
            None
        };
        let normal = || {
            while let Ok((revision, epoch, data)) = self.output.try_recv() {
                if revision == policy.revision && self.clipboard.delivery_allowed(epoch) {
                    return Some(Outbound {
                        revision,
                        native: false,
                        bulk: crate::features::clipboard::is_bulk(&data),
                        data,
                    });
                }
            }
            None
        };
        let preferred = !self.prefer_drag.replace(!self.prefer_drag.get());
        if preferred {
            native().or_else(normal)
        } else {
            normal().or_else(native)
        }
    }
}
impl<B: Backend> Drop for Local<B> {
    fn drop(&mut self) {
        self.clipboard.suspend();
        if let Some(drag) = self.drag.borrow_mut().take() {
            drag.endpoint.close();
        }
        self.sender.abort();
    }
}
