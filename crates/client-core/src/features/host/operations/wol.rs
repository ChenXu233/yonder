//! Optional account-owned LAN registration and WoL relay, independent of media threads.
pub mod setup;
#[cfg(test)]
mod tests;
use crate::features::host::access::Authority;
use crate::features::wol::{Interface, LanInfo, Sent, Target};
use crate::i18n::t;
use crate::transport::NetworkChanges;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

pub trait Backend: super::Account {
    type Watcher: Send;
    fn watch(changes: Arc<NetworkChanges>) -> Result<Self::Watcher>;
    fn inventory() -> Result<Vec<Interface>>;
    /// Invoke `valid` before every write, including retries on the same socket.
    fn send(
        target: Target,
        valid: impl Fn() -> bool + Send + 'static,
    ) -> impl Future<Output = Result<Sent>> + Send;
    fn relay(&self) -> &Handle;
    fn access(&self) -> Access;
    fn wol_status(&self, revision: u64, status: Status);
    fn wol_info(
        &self,
        info: farwing_protocol::api::WolInfoRequest,
    ) -> impl Future<Output = Result<bool>> + Send;
}

/// Registering this machine for wake does not authorize waking its neighbours.
pub struct Access {
    account: bool,
    allowed: bool,
    relay: bool,
    enabled: bool,
}

impl Access {
    pub fn new(owner: &Authority, guest: bool, relay: bool, enabled: bool) -> Self {
        Self {
            account: owner.active() && !guest,
            allowed: owner.allowed(),
            relay,
            enabled,
        }
    }

    pub fn relay_permitted(&self) -> bool {
        self.account && self.allowed && self.relay
    }

    pub fn registration_permitted(&self) -> bool {
        self.account && self.allowed && (self.relay || self.enabled)
    }

    fn inactive_message(&self) -> &'static str {
        if !self.relay && !self.enabled {
            t().features.wol_all_off
        } else if !self.allowed {
            t().features.wol_connections_off
        } else {
            t().features.wol_waiting_account
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Status {
    pub message: String,
    pub error: Option<String>,
    pub interface_name: Option<String>,
    pub network: Option<LanInfo>,
    pub support_wol: Option<bool>,
    pub registered_at: Option<i64>,
    pub last_sent_at: Option<i64>,
    pub packets_sent: u64,
    pub skipped: u64,
    pub reporting: bool,
}
#[derive(Default)]
struct Control {
    revision: AtomicU64,
    online: AtomicBool,
    force: AtomicBool,
    changed: Notify,
    binding: Mutex<Option<(u64, mpsc::Sender<Queued>)>>,
    next: AtomicU64,
    network: Arc<NetworkChanges>,
}
#[derive(Clone, Default)]
pub struct Handle(Arc<Control>);
struct Queued {
    target: Target,
    revision: u64,
    room: CancellationToken,
    received: Instant,
    network_revision: u64,
}
impl Handle {
    pub fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }
    pub fn change(&self) {
        self.0.revision.fetch_add(1, Ordering::AcqRel);
        self.0.changed.notify_one();
    }
    pub fn refresh(&self) {
        self.0.force.store(true, Ordering::Release);
        self.0.changed.notify_one();
    }
    pub fn online(&self, value: bool) {
        if self.0.online.swap(value, Ordering::AcqRel) != value {
            if value {
                self.0.force.store(true, Ordering::Release);
            }
            self.change();
        }
    }
    pub fn push(
        &self,
        push: &farwing_protocol::realtime::Envelope,
        room: &CancellationToken,
    ) -> bool {
        let target = match Target::parse(push) {
            Ok(Some(t)) => t,
            Ok(None) => return false,
            Err(_) => {
                tracing::warn!("invalid WoL push discarded");
                return true;
            }
        };
        if !self.0.online.load(Ordering::Acquire) || room.is_cancelled() {
            return true;
        }
        if let Some((_, sender)) = &*super::lock(&self.0.binding) {
            if sender
                .try_send(Queued {
                    target,
                    revision: self.revision(),
                    room: room.clone(),
                    received: Instant::now(),
                    network_revision: self.0.network.revision(),
                })
                .is_err()
            {
                tracing::warn!("WoL request queue full; request discarded");
            }
        }
        true
    }
}
pub struct Running {
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
    handle: Handle,
    binding: u64,
}
impl Running {
    pub fn start(client: impl Backend) -> Option<Self> {
        if client.is_guest() {
            return None;
        }
        let handle = client.relay().clone();
        let binding = handle.0.next.fetch_add(1, Ordering::AcqRel);
        let (tx, rx) = mpsc::channel(8);
        *super::lock(&handle.0.binding) = Some((binding, tx));
        handle.change();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let task = tokio::spawn(async move {
            run(client, rx, stopped).await;
        });
        Some(Self {
            stop,
            task,
            handle,
            binding,
        })
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.cancel();
        self.task.abort();
        let mut binding = super::lock(&self.handle.0.binding);
        if binding.as_ref().is_some_and(|(id, _)| *id == self.binding) {
            *binding = None;
            self.handle.online(false);
        }
    }
}
fn allowed(client: &impl Backend, revision: u64, stop: &CancellationToken) -> bool {
    !stop.is_cancelled()
        && client.active()
        && client.access().registration_permitted()
        && client.relay().revision() == revision
        && client.relay().0.online.load(Ordering::Acquire)
}
struct ReportTask {
    revision: u64,
    network_revision: u64,
    info: LanInfo,
    task: tokio::task::JoinHandle<Result<bool>>,
}
impl Drop for ReportTask {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn run<B: Backend>(client: B, mut requests: mpsc::Receiver<Queued>, stop: CancellationToken) {
    let handle = client.relay().clone();
    let ended = client.ended();
    let changes = handle.0.network.clone();
    let mut watcher: Option<B::Watcher> = None;
    let mut dirty = true;
    let mut last_attempt: Option<LanInfo> = None;
    let mut report: Option<ReportTask> = None;
    let mut status = Status::default();
    let mut recent: VecDeque<(Target, Instant)> = VecDeque::new();
    loop {
        if stop.is_cancelled() || ended.is_cancelled() {
            break;
        }
        if dirty {
            dirty = false;
            let revision = handle.revision();
            let force = handle.0.force.swap(false, Ordering::AcqRel);
            if !allowed(&client, revision, &stop) {
                report = None;
                watcher = None;
                last_attempt = None;
                recent.clear();
                while requests.try_recv().is_ok() {}
                status = Status {
                    message: client.access().inactive_message().into(),
                    ..Default::default()
                };
                client.wol_status(revision, status.clone());
            } else {
                let result = async {
                    if watcher.is_none() {
                        watcher = Some(B::watch(changes.clone())?);
                    }
                    let network_revision = changes.revision();
                    let list =
                        tokio::task::spawn_blocking(B::inventory)
                            .await
                            .map_err(|_| {
                                anyhow::anyhow!(t().features.wol_network_read_interrupted)
                            })??;
                    ensure!(
                        allowed(&client, revision, &stop) && network_revision == changes.revision(),
                        "{}",
                        t().features.wol_permission_changed
                    );
                    let primary = list
                        .iter()
                        .find(|i| i.default_metric.is_some())
                        .ok_or_else(|| anyhow::anyhow!(t().features.wol_no_default_network))?;
                    let info = primary.registration();
                    status.interface_name = Some(primary.name.clone());
                    status.network = Some(info.clone());
                    if !force
                        && report.as_ref().is_some_and(|r| {
                            r.info == info
                                && r.revision == revision
                                && r.network_revision == network_revision
                        })
                    {
                        return Ok(());
                    }
                    report = None;
                    if !force && last_attempt.as_ref() == Some(&info) {
                        status.reporting = false;
                        return Ok(());
                    }
                    status.reporting = true;
                    status.support_wol = None;
                    status.message = t().features.wol_registering.into();
                    status.error = None;
                    client.wol_status(revision, status.clone());
                    let reporting_client = client.clone();
                    let payload = info.clone().into();
                    report = Some(ReportTask {
                        revision,
                        network_revision,
                        info,
                        task: tokio::spawn(async move { reporting_client.wol_info(payload).await }),
                    });
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                if let Err(e) = result {
                    report = None;
                    last_attempt = None;
                    status.network = None;
                    status.interface_name = None;
                    status.support_wol = None;
                    status.registered_at = None;
                    status.reporting = false;
                    status.message = t().features.wol_registration_incomplete.into();
                    status.error = Some(e.to_string());
                }
                client.wol_status(revision, status.clone());
            }
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            _ = ended.cancelled() => break,
            _ = handle.0.changed.notified() => dirty = true,
            _ = changes.notify.notified() => {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = ended.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {}
                }
                dirty = true;
            },
            result = async {
                match &mut report {
                    Some(r) => (&mut r.task).await,
                    None => std::future::pending().await,
                }
            } => {
                let completed = report.take().unwrap();
                if allowed(&client, completed.revision, &stop)
                    && completed.network_revision == changes.revision()
                {
                    last_attempt = Some(completed.info.clone());
                    status.reporting = false;
                    match result.map_err(|_| anyhow::anyhow!(t().features.wol_registration_interrupted)).and_then(|r| r) {
                        Ok(supported) => {
                            status.support_wol = Some(supported);
                            status.registered_at = Some(chrono::Utc::now().timestamp());
                            status.message = t().features.wol_registered.into();
                            status.error = None;
                        }
                        Err(error) => {
                            status.message = t().features.wol_registration_incomplete.into();
                            status.error = Some(error.to_string());
                        }
                    }
                    client.wol_status(completed.revision, status.clone());
                } else {
                    dirty = true;
                }
            },
            request = requests.recv() => {
                let Some(request) = request else { break; };
                relay(&client, request, &stop, watcher.is_some(), &mut recent, &mut status).await;
            }
        }
    }
}

impl Queued {
    fn allowed(&self, client: &impl Backend, stop: &CancellationToken) -> bool {
        client.access().relay_permitted()
            && allowed(client, self.revision, stop)
            && !self.room.is_cancelled()
            && client.relay().0.network.revision() == self.network_revision
    }
}

async fn relay<B: Backend>(
    client: &B,
    request: Queued,
    stop: &CancellationToken,
    watched: bool,
    recent: &mut VecDeque<(Target, Instant)>,
    status: &mut Status,
) {
    if !request.allowed(client, stop) {
        return;
    }
    let revision = request.revision;
    if request.received.elapsed() > Duration::from_secs(5) {
        status.skipped += 1;
        status.error = Some(t().features.wol_request_expired.into());
        client.wol_status(revision, status.clone());
        return;
    }
    recent.retain(|(_, at)| at.elapsed() < Duration::from_secs(2));
    if recent.iter().any(|(target, _)| *target == request.target) {
        status.skipped += 1;
        client.wol_status(revision, status.clone());
        return;
    }
    if recent.len() == 64 {
        recent.pop_front();
    }
    recent.push_back((request.target, Instant::now()));
    let result = if watched {
        let sender = client.clone();
        let stopped = stop.clone();
        B::send(request.target, move || request.allowed(&sender, &stopped)).await
    } else {
        Err(anyhow::anyhow!(t().features.wol_watch_not_ready))
    };
    match result {
        Ok(sent) => {
            status.packets_sent += u64::from(sent.sent);
            status.last_sent_at = Some(chrono::Utc::now().timestamp());
            status.message = (t().features.wol_packets_sent)(sent.sent, sent.attempted);
            status.error = None;
            tracing::info!(
                sent = sent.sent,
                attempted = sent.attempted,
                "WoL relay packets submitted"
            );
        }
        Err(e) => {
            status.skipped += 1;
            status.error = Some(e.to_string());
            tracing::warn!(%e, "WoL relay request not completed");
        }
    }
    client.wol_status(revision, status.clone());
}
