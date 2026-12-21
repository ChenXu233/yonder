//! On-demand local setup. Cloud permission and relay permission are independent.
use crate::i18n::t;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio_util::sync::CancellationToken;

/// A stable native identifier paired with a physical adapter address.
pub trait Key: Clone + Eq + Send + 'static {
    fn validate(&self) -> Result<()>;
    /// Twelve hexadecimal digits, without separators.
    fn mac(&self) -> &str;
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Adapter<K, P> {
    pub key: K,
    pub name: String,
    pub description: String,
    pub index: u32,
    pub connected: bool,
    pub items: Vec<P>,
    pub errors: Vec<String>,
}

pub trait Backend: super::Backend {
    type Key: Key;
    type Property: Clone + Send + 'static;
    fn setup(&self) -> &Handle<Self::Key>;
    fn wol_setup_status(&self, status: Status<Self::Key, Self::Property>);
    fn wol_enabled(&self) -> impl Future<Output = Result<bool>> + Send;
    fn set_wol_enabled(&self, enabled: bool) -> impl Future<Output = Result<()>> + Send;
    fn hardware(
        key: Option<Self::Key>,
        configure: bool,
        stop: CancellationToken,
    ) -> impl Future<Output = Result<Vec<Adapter<Self::Key, Self::Property>>>> + Send;
    fn unattended() -> bool;
    fn ensure_startup() -> Result<()>;
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Status<K, P> {
    pub busy: bool,
    pub checked: bool,
    pub enabled: Option<bool>,
    pub adapters: Vec<Adapter<K, P>>,
    pub default_index: Option<u32>,
    pub unattended: bool,
    pub message: String,
    pub error: Option<String>,
}

impl<K, P> Default for Status<K, P> {
    fn default() -> Self {
        Self {
            busy: false,
            checked: false,
            enabled: None,
            adapters: Vec::new(),
            default_index: None,
            unattended: false,
            message: String::new(),
            error: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Action<K> {
    Check,
    Configure(K),
    Enable { adapter: K, confirmed: bool },
    Disable,
}
struct Control<K> {
    sender: Mutex<Option<tokio::sync::mpsc::Sender<Action<K>>>>,
    busy: AtomicBool,
    enabled: AtomicBool,
}
#[derive(Clone)]
pub struct Handle<K>(Arc<Control<K>>);

impl<K> Default for Handle<K> {
    fn default() -> Self {
        Self(Arc::new(Control {
            sender: Mutex::default(),
            busy: AtomicBool::default(),
            enabled: AtomicBool::default(),
        }))
    }
}

impl<K: Key> Handle<K> {
    pub fn enabled(&self) -> bool {
        self.0.enabled.load(Ordering::Acquire)
    }
    pub fn act(&self, action: Action<K>) -> Result<()> {
        if let Action::Configure(key) | Action::Enable { adapter: key, .. } = &action {
            key.validate()?;
        }
        ensure!(
            !self.0.busy.swap(true, Ordering::AcqRel),
            "{}",
            t().features.wol_setup_in_progress
        );
        let result = super::super::lock(&self.0.sender)
            .as_ref()
            .context(t().features.wol_account_service_not_ready)
            .and_then(|tx| {
                tx.try_send(action)
                    .map_err(|_| anyhow::anyhow!(t().features.wol_setup_unavailable))
            });
        if result.is_err() {
            self.0.busy.store(false, Ordering::Release);
        }
        result
    }
}
pub struct Running<K> {
    task: tokio::task::JoinHandle<()>,
    stop: CancellationToken,
    handle: Handle<K>,
}
impl<K: Key> Running<K> {
    pub fn start(client: impl Backend<Key = K>) -> Option<Self> {
        if client.is_guest() {
            return None;
        }
        let handle = client.setup().clone();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        *super::super::lock(&handle.0.sender) = Some(tx);
        let stop = client.ended().child_token();
        let token = stop.clone();
        let worker = handle.clone();
        let task = tokio::spawn(async move {
            let mut status = Status::default();
            match client.wol_enabled().await {
                Ok(enabled) => {
                    status.enabled = Some(enabled);
                    worker.0.enabled.store(enabled, Ordering::Release);
                    client.relay().change();
                }
                Err(e) => {
                    status.error = Some((t().features.wol_status_read_failed)(&e.to_string()));
                }
            }
            client.wol_setup_status(status.clone());
            loop {
                let action = tokio::select! {biased;_=token.cancelled()=>break,v=rx.recv()=>match v {Some(v)=>v,None=>break}};
                status.busy = true;
                status.error = None;
                status.message = t().features.wol_setup_working.into();
                client.wol_setup_status(status.clone());
                let result = perform(&client, action, &mut status, &token).await;
                let enabled = status.enabled == Some(true);
                if worker.0.enabled.swap(enabled, Ordering::AcqRel) != enabled {
                    client.relay().change();
                }
                status.busy = false;
                if let Err(e) = result {
                    status.error = Some(format!("{e:#}"));
                    status.message = t().features.wol_operation_incomplete.into();
                }
                client.wol_setup_status(status.clone());
                worker.0.busy.store(false, Ordering::Release);
            }
        });
        Some(Self { task, stop, handle })
    }
}
impl<K> Drop for Running<K> {
    fn drop(&mut self) {
        self.stop.cancel();
        self.task.abort();
        super::super::lock(&self.handle.0.sender).take();
        self.handle.0.busy.store(false, Ordering::Release);
        self.handle.0.enabled.store(false, Ordering::Release);
    }
}
fn active(client: &impl Backend, stop: &CancellationToken) -> Result<()> {
    ensure!(
        !stop.is_cancelled() && client.active() && !client.is_guest(),
        "{}",
        t().features.host_account_session_ended
    );
    Ok(())
}
async fn perform<B: Backend>(
    client: &B,
    action: Action<B::Key>,
    status: &mut Status<B::Key, B::Property>,
    stop: &CancellationToken,
) -> Result<()> {
    active(client, stop)?;
    match action {
        Action::Check => {
            // Independent results: a cloud error must not hide usable hardware diagnostics.
            let (hardware, cloud, network) = tokio::join!(
                B::hardware(None, false, stop.clone()),
                client.wol_enabled(),
                tokio::task::spawn_blocking(B::inventory)
            );
            active(client, stop)?;
            status.adapters = hardware?;
            let network = network.map_err(anyhow::Error::from).and_then(|r| r);
            status.default_index = network.ok().and_then(|rows| {
                rows.into_iter()
                    .find(|r| r.default_metric.is_some())
                    .map(|r| r.index)
            });
            status.unattended = B::unattended();
            status.checked = true;
            status.enabled = None;
            status.enabled = Some(cloud?);
            status.message = t().features.wol_check_done.into();
        }
        Action::Configure(key) => {
            ensure!(
                status.checked && status.adapters.iter().any(|a| a.key == key),
                "{}",
                t().features.wol_no_adapter_selected
            );
            let rows = B::hardware(Some(key.clone()), true, stop.clone()).await?;
            active(client, stop)?;
            let adapter = rows
                .into_iter()
                .next()
                .context(t().features.wol_adapter_removed)?;
            let partial = !adapter.errors.is_empty();
            status.adapters.retain(|a| a.key != key);
            status.adapters.push(adapter);
            status.message = if partial {
                t().features.wol_adapter_partial
            } else {
                t().features.wol_adapter_configured
            }
            .into();
        }
        Action::Enable {
            adapter: key,
            confirmed,
        } => {
            ensure!(confirmed, "{}", t().features.wol_not_confirmed);
            ensure!(
                client.access().allowed,
                "{}",
                t().features.wol_connections_off
            );
            ensure!(
                status.checked && status.adapters.iter().any(|a| a.key == key),
                "{}",
                t().features.wol_no_adapter_selected
            );
            // Revalidate physical identity and current network just before any cloud write.
            let rows = B::hardware(Some(key.clone()), false, stop.clone()).await?;
            let adapter = rows
                .into_iter()
                .next()
                .context(t().features.wol_adapter_removed)?;
            ensure!(
                adapter.connected,
                "{}",
                t().features.wol_adapter_disconnected
            );
            let info = tokio::task::spawn_blocking(B::inventory)
                .await??
                .into_iter()
                .find(|i| {
                    i.index == adapter.index
                        && i.mac
                            .iter()
                            .map(|v| format!("{v:02X}"))
                            .collect::<String>()
                            .eq_ignore_ascii_case(key.mac())
                })
                .context(t().features.wol_adapter_no_ipv4)?;
            // Relay registration also uses the primary route; avoid two independent owners
            // repeatedly replacing a device's LAN identity with different adapters.
            ensure!(
                info.default_metric.is_some(),
                "{}",
                t().features.wol_adapter_not_default
            );
            ensure!(
                tokio::task::spawn_blocking(B::inventory)
                    .await??
                    .first()
                    .is_some_and(|i| i.index == info.index),
                "{}",
                t().features.wol_default_network_changed
            );
            active(client, stop)?;
            client
                .wol_info(info.registration().into())
                .await
                .context(t().features.wol_registration_failed)?;
            active(client, stop)?;
            ensure!(
                client.access().allowed,
                "{}",
                t().features.wol_connections_turned_off
            );
            status.enabled = None;
            let saved = client.set_wol_enabled(true).await;
            let readback = client.wol_enabled().await;
            status.enabled = readback.as_ref().ok().copied();
            saved.context(t().features.wol_enable_unconfirmed)?;
            ensure!(
                readback.context(t().features.wol_readback_failed)?,
                "{}",
                t().features.wol_still_off
            );
            active(client, stop)?;
            // Only the validated account owner installs startup, after cloud confirmation.
            B::ensure_startup()?;
            client.relay().refresh();
            status.message = t().features.wol_turned_on.into();
        }
        Action::Disable => {
            status.enabled = None;
            let saved = client.set_wol_enabled(false).await;
            let readback = client.wol_enabled().await;
            status.enabled = readback.as_ref().ok().copied();
            saved.context(t().features.wol_disable_unconfirmed)?;
            ensure!(
                !readback.context(t().features.wol_readback_failed)?,
                "{}",
                t().features.wol_still_on
            );
            client.relay().refresh();
            status.message = t().features.wol_turned_off.into();
        }
    }
    Ok(())
}
