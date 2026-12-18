//! One explicit diagnostic job per owned device. Uses a data-only shared lease.
use super::{Controller, Snapshot, lock};
use crate::{
    account::api::DeviceInfo,
    diagnostics::bundle,
    i18n::t,
    media::ConnectionMediaOptions,
    session::controller::{
        connection::{ControllerConnection, ServiceClient},
        shared::key,
    },
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

struct Job {
    view: Mutex<Snapshot>,
    cancel: CancellationToken,
    done: CancellationToken,
}

fn jobs() -> &'static Mutex<HashMap<String, Arc<Job>>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Arc<Job>>>> = OnceLock::new();
    JOBS.get_or_init(Mutex::default)
}

pub fn snapshot(controller: &str, target: &str) -> Option<Snapshot> {
    lock(jobs())
        .get(&key(controller, target))
        .map(|job| lock(&job.view).clone())
}

pub fn cancel(controller: &str, target: &str) {
    if let Some(job) = lock(jobs()).get(&key(controller, target)) {
        job.cancel.cancel();
        lock(&job.view).progress.stage = t().session.rdiag_cancelling.into();
    }
}

/// Start an explicit download for the signed-in device. Resolve its local
/// destination only after the host has allowed the request.
pub fn start<C: ServiceClient>(
    client: Arc<C>,
    device: DeviceInfo,
    options: ConnectionMediaOptions,
    output_directory: impl FnOnce() -> Result<PathBuf> + Send + 'static,
) {
    let key = key(&client.account().device_id(), &device.device_id);
    let mut jobs = lock(jobs());
    if jobs.get(&key).is_some_and(|job| !job.done.is_cancelled()) {
        return;
    }
    let job = Arc::new(Job {
        view: Mutex::new(Snapshot {
            busy: true,
            progress: bundle::Progress {
                stage: t().session.rdiag_connecting.into(),
                step: bundle::Step::Other,
                completed: 0,
                total: 0,
            },
            ..Default::default()
        }),
        cancel: client.account().ended().child_token(),
        done: CancellationToken::new(),
    });
    jobs.insert(key, job.clone());
    tokio::spawn(async move {
        let _done = job.done.clone().drop_guard();
        let result = run(client.as_ref(), &device, options, &job, output_directory).await;
        let mut view = lock(&job.view);
        match result {
            Ok(value) => *view = value,
            Err(error) => {
                view.cancelled = job.cancel.is_cancelled();
                if view.cancelled {
                    view.error = None;
                    view.progress.stage = t().session.rdiag_cancelled_short.into();
                } else {
                    // Keep the error chain in diagnostics, not in the product label.
                    tracing::warn!(error = %format!("{error:#}"), "remote diagnostic request failed");
                    view.error = Some(error.to_string());
                }
                view.path = None;
            }
        }
        view.busy = false;
    });
}

pub async fn shutdown_all() {
    let jobs = std::mem::take(&mut *lock(jobs()));
    for job in jobs.values() {
        job.cancel.cancel()
    }
    for job in jobs.values() {
        job.done.cancelled().await
    }
}

async fn run<C: ServiceClient>(
    client: &C,
    device: &DeviceInfo,
    options: ConnectionMediaOptions,
    job: &Job,
    output_directory: impl FnOnce() -> Result<PathBuf>,
) -> Result<Snapshot> {
    let client = client.account();
    let list = tokio::select! {
        _ = job.cancel.cancelled() => anyhow::bail!("{}", t().session.rdiag_cancelled),
        list = client.list_devices() => list.context(t().session.rdiag_device_state_unreadable)?,
    };
    let target = list.with_capability(&device.device_id, farwing_protocol::caps::DIAGNOSTICS)?;
    target
        .validated_device_id()
        .context(t().session.rdiag_device_info_invalid)?;
    ensure!(
        target.platform == farwing_protocol::Platform::Windows
            && target.device_id != client.device_id()
            && target.is_connected()
            && target.controllable
            && target.controlled_support,
        "{}",
        t().session.rdiag_device_unavailable
    );
    let policy = client.feature_catalog().policy_for(target);
    let connection = ControllerConnection::<C::Peer>::connect_diagnostics(
        client,
        target,
        policy,
        options,
        &job.cancel,
    )
    .await
    .context(t().session.rdiag_connect_failed)?;
    lock(&job.view).progress.stage = t().session.rdiag_waiting_response.into();
    let wire = connection.stream_control_handle().diagnostics().clone();
    let result = collect(&wire, job, output_directory).await;
    let closed = connection.close().await;
    match result {
        Ok(snapshot) => {
            if let Err(error) = closed {
                tracing::debug!(%error, "diagnostic lease release after completed download");
            }
            Ok(snapshot)
        }
        Err(error) => Err(error),
    }
}

async fn collect(
    wire: &Controller,
    job: &Job,
    output_directory: impl FnOnce() -> Result<PathBuf>,
) -> Result<Snapshot> {
    tokio::select! {
        _ = job.cancel.cancelled() => anyhow::bail!("{}", t().session.rdiag_cancelled),
        ready = tokio::time::timeout(Duration::from_secs(15), wait_for_permission(wire)) => {
            ready.context(t().session.rdiag_no_response)??;
        }
    }
    let directory = output_directory()
        .map_err(|error| anyhow::anyhow!((t().session.rdiag_fetch_failed)(&error.to_string())))?;
    wire.start(directory)
        .context(t().session.rdiag_start_failed)?;
    loop {
        let snapshot = wire.snapshot();
        if !snapshot.busy {
            if let Some(error) = &snapshot.error {
                anyhow::bail!("{}", (t().session.rdiag_fetch_failed)(error));
            }
            ensure!(
                snapshot.path.is_some(),
                "{}",
                t().session.rdiag_remote_incomplete
            );
            return Ok(snapshot);
        }
        *lock(&job.view) = snapshot;
        tokio::select! {
            _ = job.cancel.cancelled() => {
                wire.cancel();
                // Keep our lease until the receiver has removed the partial file.
                while wire.snapshot().busy {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                anyhow::bail!("{}", t().session.rdiag_cancelled);
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
}

async fn wait_for_permission(wire: &Controller) -> Result<()> {
    loop {
        ensure!(!wire.is_closed(), "{}", t().session.rdiag_connection_closed);
        let view = wire.snapshot();
        if view.supported {
            ensure!(view.allowed, "{}", t().session.rdiag_files_not_allowed);
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
#[tokio::test]
async fn denied_and_cancelled_jobs_leave_the_local_directory_untouched() -> Result<()> {
    use super::wire::{Body, Status, frame};

    let job = Job {
        view: Mutex::default(),
        cancel: CancellationToken::new(),
        done: CancellationToken::new(),
    };
    let directory = || panic!("resolved the directory without permission");
    let denied = Controller::default();
    denied.receive(&frame(0, 0, Body::Status(Status { allowed: false })))?;
    let error = collect(&denied, &job, directory)
        .await
        .err()
        .expect("denied");
    assert_eq!(error.to_string(), t().session.rdiag_files_not_allowed);

    job.cancel.cancel();
    let error = collect(&Controller::default(), &job, directory)
        .await
        .err()
        .expect("cancelled before the host replied");
    assert_eq!(error.to_string(), t().session.rdiag_cancelled);
    Ok(())
}
