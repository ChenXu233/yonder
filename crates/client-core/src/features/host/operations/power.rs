//! Authenticated host-room power requests. Never accepts peer DATA channel commands.
use crate::i18n::t;
use crate::session::host::{Backend as SessionBackend, LocalEvents};
use anyhow::{Context, Result, ensure};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Action {
    Shutdown,
    Reboot,
}

pub trait Backend: super::Account {
    fn power_permitted(&self) -> bool;
    fn probe() -> Result<()>;
    fn power_response(
        &self,
        request_id: String,
        code: i32,
        message: String,
    ) -> impl Future<Output = Result<()>> + Send;
    fn begin_power(&self) -> Result<()>;
    /// Called on a dedicated thread after the permission and request checks.
    fn execute(&self, action: Action) -> Result<()>;
    fn power_result(&self, result: Result<(), String>);
}

#[derive(Debug)]
struct Command {
    action: Action,
    /// The server's request ID, answered with the result.
    call_id: String,
}
fn parse(push: &farwing_protocol::realtime::Envelope) -> Result<Option<Command>> {
    use farwing_protocol::api::PowerAction;
    if push.kind != farwing_protocol::realtime::types::POWER_REQUEST {
        return Ok(None);
    }
    let request: farwing_protocol::realtime::PowerRequestPush = push.body()?;
    ensure!(
        farwing_protocol::ids::is_uuid(&request.request_id),
        "电源请求标识无效"
    );
    let action = match request.action {
        PowerAction::Reboot => Action::Reboot,
        PowerAction::Shutdown => Action::Shutdown,
        PowerAction::Wake => anyhow::bail!("在线设备不处理唤醒请求"),
    };
    Ok(Some(Command {
        action,
        call_id: request.request_id,
    }))
}
#[derive(Default)]
struct State {
    binding: u64,
    epoch: u64,
    busy: bool,
    committed: bool,
    sender: Option<mpsc::Sender<Request>>,
    seen: VecDeque<String>,
}
#[derive(Clone, Default)]
pub struct Handle(Arc<Mutex<State>>);
impl Handle {
    pub fn invalidate(&self) {
        let mut s = super::lock(&self.0);
        s.epoch = s.epoch.wrapping_add(1);
        s.busy = false;
        s.committed = false;
    }
    pub fn push(&self, push: &farwing_protocol::realtime::Envelope) -> bool {
        let command = match parse(push) {
            Ok(Some(c)) => c,
            Ok(None) => return false,
            Err(_) => {
                tracing::warn!("invalid host power push discarded");
                return true;
            }
        };
        let mut s = super::lock(&self.0);
        if s.busy || s.committed {
            return true;
        }
        if s.seen.contains(&command.call_id) {
            return true;
        }
        let Some(sender) = s.sender.clone() else {
            return true;
        };
        if s.seen.len() == 64 {
            s.seen.pop_front();
        }
        s.seen.push_back(command.call_id.clone());
        s.busy = true;
        let request = Request {
            command,
            owner: self.clone(),
            binding: s.binding,
            epoch: s.epoch,
        };
        // Never drop a request under the same lock its destructor needs.
        drop(s);
        if let Err(error) = sender.try_send(request) {
            drop(error);
        }
        true
    }
    pub fn bind(&self) -> Inbox {
        let (tx, rx) = mpsc::channel(1);
        let mut s = super::lock(&self.0);
        s.binding = s.binding.wrapping_add(1);
        s.busy = false;
        s.sender = Some(tx);
        Inbox {
            owner: self.clone(),
            binding: s.binding,
            receiver: rx,
            preparing: None,
        }
    }
}
pub struct Request {
    command: Command,
    owner: Handle,
    binding: u64,
    epoch: u64,
}
impl Request {
    fn valid(&self) -> bool {
        let s = super::lock(&self.owner.0);
        s.binding == self.binding && s.epoch == self.epoch && s.busy && !s.committed
    }
    fn action(&self) -> Action {
        self.command.action
    }
    fn claim(&self) -> Result<()> {
        let mut s = super::lock(&self.owner.0);
        ensure!(
            s.binding == self.binding && s.epoch == self.epoch && s.busy && !s.committed,
            "{}",
            t().features.power_request_cancelled
        );
        s.committed = true;
        Ok(())
    }
    async fn finish(
        self,
        client: &impl Backend,
        disconnect: impl Future<Output = ()> + Send,
    ) -> Result<()> {
        anyhow::ensure!(
            self.valid() && client.active(),
            "{}",
            t().features.power_request_cancelled
        );
        client.begin_power()?;
        // Tell every participant first, so its viewer waits for the
        // host to come back instead of reporting a closed session.
        use crate::protocol::host_event::kind;
        let event = match self.action() {
            Action::Reboot => kind::RESTARTING,
            Action::Shutdown => kind::SHUTTING_DOWN,
        };
        crate::features::host::participants::broadcast_host_event(event);
        tokio::time::sleep(Duration::from_millis(400)).await;
        disconnect.await;
        // Keep the presence access lease: the system may cancel shutdown for
        // unsaved applications, and the owner must still be reconnectable.
        let client = client.clone();
        let action = self.action();
        let (completed, result) = tokio::sync::oneshot::channel();
        // Thread-scoped privileges cannot leak into a reused runtime worker.
        std::thread::Builder::new()
            .name("host-power".into())
            .spawn(move || {
                let _ = completed.send(self.execute(&client));
            })
            .context(t().session.power_start_failed)?;
        result.await.context(t().session.power_interrupted)??;
        tracing::info!(?action, "system accepted remote power request");
        Ok(())
    }
    fn execute(&self, client: &impl Backend) -> Result<()> {
        ensure!(
            client.active() && client.power_permitted(),
            "{}",
            t().features.power_permission_revoked
        );
        self.claim()?;
        let result = client.execute(self.command.action);
        if result.is_err() {
            let mut s = super::lock(&self.owner.0);
            if s.binding == self.binding && s.epoch == self.epoch {
                s.committed = false;
            }
        }
        result
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        let mut s = super::lock(&self.owner.0);
        if s.binding == self.binding && s.epoch == self.epoch {
            s.busy = false;
        }
    }
}
pub enum Event {
    Prepare(Request),
    Ready(Result<Request>),
}
pub struct Inbox {
    owner: Handle,
    binding: u64,
    receiver: mpsc::Receiver<Request>,
    preparing: Option<tokio::task::JoinHandle<Result<Request>>>,
}
impl Inbox {
    async fn next(&mut self) -> Event {
        tokio::select! {
            request = self.receiver.recv() => match request {
                Some(request) => Event::Prepare(request),
                None => std::future::pending().await,
            },
            result = async {
                match &mut self.preparing {
                    Some(task) => task.await,
                    None => std::future::pending().await,
                }
            } => {
                self.preparing = None;
                Event::Ready(result
                    .map_err(|error| anyhow::anyhow!((t().features.power_prepare_interrupted)(&error.to_string())))
                    .and_then(|r| r))
            }
        }
    }
    fn prepare(&mut self, request: Request, client: impl Backend) {
        if let Some(old) = self.preparing.take() {
            old.abort();
        }
        self.preparing = Some(tokio::spawn(async move {
            let ended = client.ended();
            tokio::select! {
                biased;
                _ = ended.cancelled() => anyhow::bail!("{}", t().features.power_signed_out),
                result = tokio::time::timeout(Duration::from_secs(15), prepare(request, &client)) =>
                    result.map_err(|_| anyhow::anyhow!(t().features.power_prepare_timeout))?
            }
        }));
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        if let Some(task) = self.preparing.take() {
            task.abort();
        }
        let mut s = super::lock(&self.owner.0);
        if s.binding == self.binding {
            s.binding = s.binding.wrapping_add(1);
            s.sender = None;
            s.busy = false;
        }
    }
}
async fn prepare<B: Backend>(request: Request, client: &B) -> Result<Request> {
    let permitted =
        request.valid() && !client.is_guest() && client.active() && client.power_permitted();
    let ready = if permitted {
        tokio::task::spawn_blocking(B::probe)
            .await
            .map_err(|_| anyhow::anyhow!(t().features.power_privilege_read_failed))
            .and_then(|r| r)
    } else {
        Err(anyhow::anyhow!(t().features.power_not_allowed_here))
    };
    if request.valid() && client.active() {
        client
            .power_response(
                request.command.call_id.clone(),
                if ready.is_ok() { 0 } else { -1 },
                if ready.is_ok() {
                    "ok".into()
                } else {
                    "power request denied".into()
                },
            )
            .await?;
    }
    ready?;
    ensure!(
        request.valid() && client.active() && client.power_permitted(),
        "{}",
        t().features.power_permission_revoked
    );
    Ok(request)
}

impl<B: SessionBackend + Backend> LocalEvents<B> for Inbox {
    type Event = Event;
    async fn next(&mut self) -> Event {
        Inbox::next(self).await
    }
    async fn handle(
        &mut self,
        event: Event,
        client: B,
        disconnect: impl Future<Output = ()> + Send,
    ) {
        match event {
            Event::Prepare(request) => {
                self.prepare(request, client);
            }
            Event::Ready(result) => {
                let operation = match result {
                    Ok(request) => request.finish(&client, disconnect).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = &operation {
                    tracing::warn!(%error,"host power request was not completed");
                }
                client.power_result(operation.map_err(|e| e.to_string()));
            }
        }
    }
}
