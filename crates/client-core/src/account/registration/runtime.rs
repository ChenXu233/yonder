//! One device registration queue per profile. An in-flight request belongs
//! to the queue, so closing the owner drops it together with its waiters.
use super::{IdentityStore, Registration, Reply, Request};
use crate::account::api::{ApiFailure, DevicePolicy};
use crate::account::auth::NativeIdentity;
use crate::account::server::ServerConfig;
use anyhow::{Context, Result};
use std::pin::Pin;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

pub enum Change {
    Policy(DevicePolicy),
    Name { expected_id: String, value: String },
}

/// A profile can delegate registration and edits to another process. Return
/// `None` when the local queue owns this command.
pub trait Backend: Clone + Send + Sync + 'static {
    fn server(&self) -> Result<ServerConfig>;
    fn register(&self, request: Request) -> impl Future<Output = Result<Reply>> + Send;
    fn report(&self, _result: Result<&str, &anyhow::Error>) {}

    fn delegate_initialization(
        &self,
        _force: bool,
    ) -> impl Future<Output = Option<Result<NativeIdentity>>> + Send {
        async { None }
    }
    fn delegate_change(&self, _change: &Change) -> impl Future<Output = Option<Result<()>>> + Send {
        async { None }
    }
}

#[derive(Clone)]
pub struct Handle {
    commands: mpsc::UnboundedSender<Command>,
    identity: watch::Receiver<NativeIdentity>,
}

pub struct Runtime {
    handle: Handle,
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}

enum Command {
    Ensure { force: bool, result: Completion },
    StartupRetry(oneshot::Sender<std::time::Duration>),
    Change(Change, oneshot::Sender<Result<()>>),
}

type Completion = oneshot::Sender<Result<NativeIdentity>>;
type Pending = Pin<Box<dyn Future<Output = (Completion, Result<Reply>)> + Send>>;

struct Initializer<S> {
    registration: Registration<S>,
    waiters: Vec<Completion>,
    pending: Option<Pending>,
}

impl Runtime {
    pub fn start(
        identities: impl IdentityStore + Send + 'static,
        backend: impl Backend,
    ) -> Result<Self> {
        let (registration, identity) = Registration::open(identities)?;
        let (commands, incoming) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let state = Initializer {
            registration,
            waiters: Vec::new(),
            pending: None,
        };
        let task = tokio::spawn(state.run(incoming, cancel.clone(), backend));
        Ok(Self {
            handle: Handle { commands, identity },
            cancel,
            task: Some(task),
        })
    }

    pub fn handle(&self) -> Handle {
        self.handle.clone()
    }

    pub async fn close(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take()
            && let Err(error) = task.await
        {
            tracing::warn!(%error, "device initializer task failed");
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.cancel.cancel();
        // Error/cancellation exits may drop the owner before normal close.
        // No HTTP completion may outlive it and write a new identity afterward.
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

impl Handle {
    pub fn identity(&self) -> NativeIdentity {
        self.identity.borrow().clone()
    }

    pub async fn ensure(&self, force: bool) -> Result<NativeIdentity> {
        let (result, response) = oneshot::channel();
        self.commands
            .send(Command::Ensure { force, result })
            .context("device initializer has stopped")?;
        response
            .await
            .context("device initializer stopped before completing the request")?
    }
    /// Save the policy that device registration reports.
    pub async fn set_policy(&self, value: DevicePolicy) -> Result<()> {
        let (result, response) = oneshot::channel();
        self.commands
            .send(Command::Change(Change::Policy(value), result))
            .context("device initializer has stopped")?;
        response
            .await
            .context("device initializer stopped before saving local permission")?
    }

    pub async fn set_name(&self, expected_id: String, value: String) -> Result<()> {
        let (result, response) = oneshot::channel();
        self.commands
            .send(Command::Change(Change::Name { expected_id, value }, result))
            .context("device initializer has stopped")?;
        response
            .await
            .context("device initializer stopped before saving name")?
    }

    pub async fn startup_retry_delay(&self) -> Result<std::time::Duration> {
        let (result, response) = oneshot::channel();
        self.commands
            .send(Command::StartupRetry(result))
            .context("device initializer has stopped")?;
        response
            .await
            .context("device initializer stopped before scheduling retry")
    }
}

impl<S: IdentityStore> Initializer<S> {
    async fn run(
        mut self,
        mut incoming: mpsc::UnboundedReceiver<Command>,
        cancel: CancellationToken,
        backend: impl Backend,
    ) {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                command = incoming.recv() => match command {
                    None => break,
                    Some(Command::StartupRetry(reply)) => {
                        let _ = reply.send(self.registration.startup_retry_delay());
                    }
                    Some(Command::Change(change, reply)) => {
                        let _ = reply.send(self.change(&backend, change).await);
                    }
                    Some(Command::Ensure { force, result }) => {
                        self.ensure(&backend, force, result).await;
                    }
                },
                (completion, result) = async { self.pending.as_mut().unwrap().await }, if self.pending.is_some() => {
                    self.pending = None;
                    match self.registration.received(result, |r| backend.report(r)) {
                        Ok(Some(identity)) => self.finish(completion, Ok(identity)),
                        Ok(None) => self.start_request(&backend, completion),
                        Err(error) => self.finish(completion, Err(error)),
                    }
                }
            }
        }
        self.pending = None;
        tracing::debug!("device initializer HTTP requests and callbacks released");
    }

    async fn change(&mut self, backend: &impl Backend, change: Change) -> Result<()> {
        if let Some(result) = backend.delegate_change(&change).await {
            let _ = self.registration.reload();
            return result;
        }
        match change {
            Change::Policy(value) => self.registration.set_policy(value),
            Change::Name { expected_id, value } => self.registration.set_name(&expected_id, value),
        }
    }

    async fn ensure(&mut self, backend: &impl Backend, force: bool, completion: Completion) {
        if let Some(value) = backend.delegate_initialization(force).await {
            if let Ok(identity) = &value {
                self.registration.publish(identity.clone());
            }
            self.finish(completion, value);
        } else if let Err(error) = self.registration.reload() {
            self.finish(completion, Err(error));
        } else if self.pending.is_some() {
            self.waiters.push(completion);
        } else if let Some(identity) = self.registration.cached_identity(force) {
            self.finish(completion, Ok(identity));
        } else {
            self.start_request(backend, completion);
        }
    }

    fn start_request(&mut self, backend: &impl Backend, completion: Completion) {
        match self.registration.request(|| backend.server()) {
            Ok(request) => {
                let backend = backend.clone();
                self.pending = Some(Box::pin(async move {
                    (completion, backend.register(request).await)
                }));
            }
            Err(error) => self.finish(completion, Err(error)),
        }
    }

    fn finish(&mut self, completion: Completion, result: Result<NativeIdentity>) {
        self.waiters.push(completion);
        for completion in self.waiters.drain(..) {
            let value = match &result {
                Ok(identity) => Ok(identity.clone()),
                Err(error) => Err(if let Some(api) = error.downcast_ref::<ApiFailure>() {
                    api.clone().into()
                } else {
                    anyhow::anyhow!("{error:#}")
                }),
            };
            let _ = completion.send(value);
        }
    }
}
