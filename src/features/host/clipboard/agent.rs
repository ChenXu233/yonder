//! Ordinary-user clipboard execution for the SYSTEM resident. Only bounded protocol frames cross IPC.
use super::{Settings, Status};
use crate::features::clipboard::Clipboard;
use crate::features::drag_drop::Windows;
use crate::i18n::t;
use crate::platform::desktop_state::desktop_available;
use crate::platform::windows::host_service::wake::Wake;
use crate::platform::windows::host_service::{pipe::Pipe, process, vault};
use anyhow::{Result, ensure};
use farwing_client_core::features::drag_drop::HostPolicy;
use farwing_client_core::features::host::clipboard::{
    self, Local, Outbound, Policy, Queue, Wait, Worker,
};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

static PREFIX: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| crate::product::pipe_name("Clipboard."));
/// How long an idle worker sleeps between desktop checks.
const IDLE: Duration = Duration::from_millis(100);
#[derive(Serialize, Deserialize)]
pub(super) struct Request {
    policy: Policy,
    pub(super) packet: Option<Vec<u8>>,
    close: bool,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Reply {
    status: Status,
    pub(super) packet: Option<Outbound>,
    #[serde(default)]
    wake: Option<String>,
}

pub(crate) struct Backend {
    queue: Queue,
    worker: tokio::task::JoinHandle<()>,
}
impl clipboard::Backend for Backend {
    async fn new(stop: CancellationToken) -> Result<Self> {
        let wake = Arc::new(Wake::new()?);
        let signal = wake.clone();
        let (queue, pump) = Queue::new(Arc::new(move || signal.notify()));
        let activity = crate::platform::windows::host_service::activity::Work::new();
        let worker = tokio::task::spawn_blocking(move || {
            let _activity = activity;
            if let Err(error) = worker(&pump, stop, wake) {
                pump.failed(error);
            }
        });
        Ok(Self { queue, worker })
    }
    fn policy(&self, settings: Settings, pull: Settings, drag: HostPolicy) {
        self.queue.policy(settings, pull, drag);
    }
    fn status(&self) -> Status {
        self.queue.status()
    }
    fn receive(&self, data: Vec<u8>) -> Result<()> {
        self.queue.receive(data)
    }
    async fn next(&self) -> Option<Outbound> {
        self.queue.next().await
    }
    async fn close(self) {
        let _ = self.worker.await;
    }
}

fn open_local(wake: Arc<Wake>) -> Result<Local<Windows>> {
    let clipboard = Clipboard::guarded(Some(Arc::new(desktop_available)));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .thread_name("clipboard-send")
        .build()?;
    Ok(Local::new(
        Windows,
        (*clipboard).clone(),
        runtime,
        Arc::new(move || wake.notify()),
    ))
}

fn worker(pump: &Worker, stop: CancellationToken, wake: Arc<Wake>) -> Result<()> {
    // The background host works through the user's agent.
    let system = crate::platform::windows::host_service::resident::is_owner();
    let local = if system {
        None
    } else {
        Some(open_local(wake.clone())?)
    };
    let mut remote: Option<Remote> = None;
    let result = pump.run(
        &stop,
        &mut remote,
        |remote, policy, packet| {
            if let Some(local) = &local {
                return local.exchange(policy, packet.as_deref());
            }
            // No interactive user before logon. Never grant SYSTEM clipboard access.
            if remote.is_none() {
                if !policy.active() || !desktop_available() {
                    return Ok((Status::default(), policy.unavailable(packet.as_deref())?));
                }
                *remote = Some(Remote::new(&stop)?);
            }
            let reply = remote.as_mut().unwrap().exchange(
                Request {
                    policy,
                    packet,
                    close: false,
                },
                &stop,
            )?;
            Ok((reply.status, reply.packet))
        },
        |remote, wait| {
            match wait {
                Wait::Output => wake.wait(None, Duration::from_millis(10)),
                Wait::Idle => {
                    // Poll an agent that could not create its own event.
                    let remote_wake = remote.as_ref().and_then(|r| r.wake.as_ref());
                    let idle = if remote.is_some() && remote_wake.is_none() {
                        Duration::from_millis(10)
                    } else {
                        IDLE
                    };
                    wake.wait(remote_wake, idle)
                }
            }
        },
    );
    if let Some(remote) = remote {
        if result.is_ok() {
            let _ = super::frame::send(
                &remote.pipe,
                Request {
                    policy: Policy::default(),
                    packet: None,
                    close: true,
                },
                || true,
            );
        }
        // An incomplete frame cannot be reused for a close request. Close the
        // data endpoint before waiting for the independent job-finished reply.
        let Remote { pipe, agent, .. } = remote;
        drop(pipe);
        // Wait for OLE cancellation/retention before closing the job.
        let _ = agent.finish();
    }
    if stop.is_cancelled() { Ok(()) } else { result }
}

struct Remote {
    pipe: Pipe,
    wake: Option<Wake>,
    agent: crate::platform::windows::host_service::user_backend::Lease,
}
impl Remote {
    fn new(stop: &CancellationToken) -> Result<Self> {
        let name = format!("{}{}", *PREFIX, uuid::Uuid::new_v4().simple());
        let pipe = Pipe::server(&name, true)?;
        let agent = crate::platform::windows::host_service::user_backend::Lease::connect(
            crate::platform::windows::host_service::user_backend::Role::Clipboard,
            &name,
            process::active_session(),
            || !stop.is_cancelled(),
        )?;
        let until = std::time::Instant::now() + Duration::from_secs(10);
        pipe.accept(|| !stop.is_cancelled() && agent.alive() && std::time::Instant::now() < until)?;
        ensure!(
            pipe.peer_pid(true)? == agent.pid,
            "{}",
            t().features.clipboard_agent_pid_mismatch
        );
        ensure!(
            pipe.peer_session(true)? == process::active_session(),
            "{}",
            t().features.clipboard_agent_session_changed
        );
        Ok(Self {
            pipe,
            agent,
            wake: None,
        })
    }
    fn exchange(&mut self, request: Request, stop: &CancellationToken) -> Result<Reply> {
        let permitted = || !stop.is_cancelled() && self.agent.alive();
        super::frame::send(&self.pipe, request, permitted)?;
        let reply: Reply = super::frame::receive(&self.pipe, Duration::from_secs(10), permitted)?;
        if self.wake.is_none()
            && let Some(name) = &reply.wake
        {
            match Wake::open(name) {
                Ok(wake) => self.wake = Some(wake),
                Err(error) => {
                    tracing::warn!(%error, "clipboard queue event unavailable; retaining idle polling")
                }
            }
        }
        Ok(reply)
    }
}

pub(crate) fn run(name: &str, parent: u32) -> Result<()> {
    ensure!(
        name.starts_with(PREFIX.as_str()) && name.len() < 150,
        "{}",
        t().features.clipboard_pipe_invalid
    );
    ensure!(
        vault::sid(std::process::id())? != "S-1-5-18",
        "{}",
        t().features.clipboard_system_account
    );
    let pipe = Pipe::client(name)?
        .ok_or_else(|| anyhow::anyhow!("{}", t().features.clipboard_session_ended))?;
    ensure!(
        pipe.peer_pid(false)? == parent,
        "{}",
        t().features.clipboard_parent_mismatch
    );
    let session = process::session(std::process::id())?;
    // A normal user cannot OpenProcess on the SYSTEM resident. Windows supplies
    // the authenticated pipe peer identity without granting process/token access.
    // The privileged parent independently accepts only its own newly spawned PID.
    ensure!(
        pipe.peer_session(false)? == session,
        "{}",
        t().features.clipboard_session_mismatch
    );
    let permitted = || {
        crate::platform::windows::host_service::user_backend::permitted()
            && process::active_session() == session
            && pipe.queued_bytes().is_ok()
    };
    let mut local = None;
    let (wake, mut wake_name) = match Wake::named() {
        Ok((wake, name)) => (Arc::new(wake), Some(name)),
        Err(error) => {
            tracing::warn!(%error, "clipboard queue event unavailable; retaining idle polling");
            (Arc::new(Wake::new()?), None)
        }
    };
    let result = (|| -> Result<()> {
        while permitted() {
            let request: Request = super::frame::receive(&pipe, Duration::from_secs(3), permitted)?;
            if request.close {
                break;
            }
            if local.is_none() {
                local = Some(open_local(wake.clone())?);
            }
            let local = local.as_ref().unwrap();
            let (status, packet) = local.exchange(request.policy, request.packet.as_deref())?;
            super::frame::send(
                &pipe,
                Reply {
                    wake: wake_name.take(),
                    packet,
                    status,
                },
                permitted,
            )?;
        }
        Ok(())
    })();
    drop(local);
    if !crate::platform::windows::host_service::user_backend::active() {
        crate::features::clipboard::shutdown();
    }
    result
}
