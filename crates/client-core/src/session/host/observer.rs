//! Watch the hosting process while the foreground UI keeps serving local requests.
use crate::account::device_change::relay::{Batch, Cursor};
use crate::features::host::{assist, settings::HostSettings};
use crate::media::publish::encoder::Capabilities;
use crate::session::presence::{PresenceEvent, PresenceState, note_device_push};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, mpsc::Sender};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub enum RemoteAction {
    Retry,
    Disconnect(String),
    /// Withdraw or restore `control` for one participant's session.
    BlockControl(String, bool),
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot<P, S, D> {
    #[serde(default)]
    pub device_changes: Option<Batch>,
    pub assistance: assist::Snapshot,
    pub publication: P,
    pub account: String,
    pub online: PresenceState,
    pub settings: HostSettings,
    pub status: S,
    pub capabilities: Option<Capabilities>,
    /// What the hosting process uses for direct connections.
    #[serde(default)]
    pub direct: D,
    /// When this process next tries the server again (Unix milliseconds),
    /// if it is waiting.
    #[serde(default)]
    pub retry_at_ms: Option<i64>,
    /// Identifies this state: equal revisions, equal snapshots.
    #[serde(default)]
    pub revision: u64,
    /// Notification pushes this process received (`account::notices`).
    #[serde(default)]
    pub notices: u64,
}

impl<P: Serialize, S: Serialize, D: Serialize> Snapshot<P, S, D> {
    /// Compute before sending, with the revision initialized to zero.
    pub fn with_revision(mut self) -> Self {
        // The retry time moves by a millisecond or two between two looks.
        let retry = self.retry_at_ms.take();
        self.revision = serde_json::to_vec(&self).map_or(0, |bytes| {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            retry.map(|at| at / 1000).hash(&mut hasher);
            hasher.finish()
        });
        self.retry_at_ms = retry;
        self
    }
}

pub trait Observer {
    type Publication;
    type Status;
    type Direct;
    fn maintaining(&self) -> bool;
    fn managed(&self) -> bool;
    /// Re-read the saved owner and retire the local session after a handoff.
    fn login_current(&self, generation: &str) -> Result<bool>;
    fn take_action(&self) -> Option<RemoteAction>;
    fn send_action(
        &self,
        generation: String,
        action: RemoteAction,
    ) -> impl Future<Output = Result<()>> + Send;
    fn snapshot(
        &self,
        cursor: Option<Cursor>,
        language: String,
        revision: Option<u64>,
    ) -> impl Future<
        Output = Result<Option<Box<Snapshot<Self::Publication, Self::Status, Self::Direct>>>>,
    > + Send;
    fn publication(&self, state: Self::Publication);
    fn direct(&self, state: Self::Direct);
    fn apply(
        &self,
        capabilities: Option<Capabilities>,
        status: Self::Status,
        settings: HostSettings,
        assistance: assist::Snapshot,
    ) -> impl Future<Output = ()> + Send;
    fn failed(&self, error: String);
}

pub async fn observe(
    backend: impl Observer,
    generation: String,
    actions: Option<Arc<tokio::sync::Notify>>,
    events: Sender<PresenceEvent>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut device_cursor = None;
    // The service's notification pushes, as last seen.
    let mut notices = None::<u64>;
    // Keep the pending watch across account checks and user actions.
    let mut revision = None::<u64>;
    let mut check = tokio::time::interval(Duration::from_secs(1));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut watch = None;
    // After a failed watch, the next one waits a moment.
    let mut next_watch = Instant::now();
    while !cancel.is_cancelled() {
        let maintaining = backend.maintaining();
        if watch.is_none() && !maintaining && Instant::now() >= next_watch {
            watch = Some(Box::pin(backend.snapshot(
                device_cursor.clone(),
                crate::i18n::language().tag().to_owned(),
                revision,
            )));
        }
        let reply = tokio::select! {
            _ = cancel.cancelled() => break,
            _ = async { actions.as_ref().expect("guarded").notified().await }, if actions.is_some() => None,
            _ = check.tick() => None,
            reply = async { watch.as_mut().expect("guarded").await }, if watch.is_some() => {
                watch = None;
                Some(reply)
            }
        };
        if maintaining {
            continue;
        }
        if !backend.login_current(&generation)? {
            break;
        }
        // Several participants may be disconnected at once.
        while let Some(action) = backend.take_action() {
            if let Err(e) = backend.send_action(generation.clone(), action).await {
                let _ = events.send(PresenceEvent::Warning((crate::i18n::t()
                    .session
                    .warning_background_failed)(
                    &format!("{e:#}")
                )));
            }
        }
        let Some(reply) = reply else {
            continue;
        };
        match reply {
            Ok(Some(snapshot)) if snapshot.account == generation => {
                revision = Some(snapshot.revision);
                crate::session::reconnect::set_remote(snapshot.retry_at_ms.map(|at| {
                    let left = (at - chrono::Utc::now().timestamp_millis()).max(0) as u64;
                    Instant::now() + Duration::from_millis(left)
                }));
                backend.publication(snapshot.publication);
                if notices.is_some_and(|seen| seen != snapshot.notices) {
                    crate::account::notices::pushed();
                }
                notices = Some(snapshot.notices);
                backend.direct(snapshot.direct);
                let _ = events.send(PresenceEvent::State(snapshot.online));
                if let Some(batch) = snapshot.device_changes {
                    device_cursor = Some(publish_changes(batch, &events));
                }
                backend
                    .apply(
                        snapshot.capabilities,
                        snapshot.status,
                        snapshot.settings,
                        snapshot.assistance,
                    )
                    .await;
            }
            Ok(Some(_)) => {
                revision = None;
                next_watch = Instant::now() + Duration::from_millis(500);
                crate::session::reconnect::set_remote(None);
                device_cursor = None;
                let _ = events.send(PresenceEvent::State(PresenceState::Connecting));
            }
            Ok(None) => (),
            Err(e) => {
                revision = None;
                next_watch = Instant::now() + Duration::from_millis(500);
                // Installation intentionally replaces the endpoint; uninstall
                // hands ownership back to portable presence. Do not publish a
                // stale RPC failure after that handoff.
                if backend.maintaining() || !backend.managed() {
                    continue;
                }
                backend.failed(format!("{e:#}"));
                let _ = events.send(PresenceEvent::State(PresenceState::Offline));
            }
        }
    }
    Ok(())
}

fn publish_changes(batch: Batch, events: &Sender<PresenceEvent>) -> Cursor {
    if batch.resync || !batch.changes.is_empty() {
        note_device_push();
    }
    if batch.resync {
        let _ = events.send(PresenceEvent::DevicesResync);
    }
    for change in batch.changes {
        let _ = events.send(PresenceEvent::DeviceChanged(change));
    }
    batch.cursor
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::device_change::{DeviceChange, relay::Relay};

    #[test]
    fn device_changes_resume_at_the_published_cursor_and_resync_on_handoff() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut relay = Relay::new();
        let cursor = publish_changes(relay.read(None), &tx);
        assert!(matches!(rx.try_recv(), Ok(PresenceEvent::DevicesResync)));

        relay.push(DeviceChange::removed("test-device".into()));
        let cursor = publish_changes(relay.read(Some(&cursor)), &tx);
        assert!(
            matches!(rx.try_recv(), Ok(PresenceEvent::DeviceChanged(change)) if change.id == "test-device")
        );
        let cursor = publish_changes(relay.read(Some(&cursor)), &tx);
        assert!(rx.try_recv().is_err());

        relay.reset();
        publish_changes(relay.read(Some(&cursor)), &tx);
        assert!(matches!(rx.try_recv(), Ok(PresenceEvent::DevicesResync)));
    }
}
