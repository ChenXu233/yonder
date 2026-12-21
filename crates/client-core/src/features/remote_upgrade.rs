//! Observe a host's locally initiated update across the old room's shutdown.
use farwing_protocol::Platform;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

// A disconnect starts readiness checks immediately. This is the fallback
// when the host announced an update but did not leave the room.
const DISCONNECT_GRACE: Duration = Duration::from_secs(21);

struct Inner {
    started: OnceLock<Instant>,
    announced: Notify,
    cancel: CancellationToken,
}

#[derive(Clone)]
pub struct RemoteUpgrade(Arc<Inner>);

impl RemoteUpgrade {
    pub(crate) fn for_target(target: Platform, cancel: &CancellationToken) -> Option<Self> {
        (target == Platform::Windows).then(|| {
            Self(Arc::new(Inner {
                started: OnceLock::new(),
                announced: Notify::new(),
                cancel: cancel.child_token(),
            }))
        })
    }

    pub(crate) fn retire(&self) {
        self.0.cancel.cancel();
    }

    /// Repeated announcements do not restart the viewer's countdown.
    pub fn started_at(&self) -> Option<Instant> {
        self.0.started.get().copied()
    }

    pub(crate) fn host_updating(&self, now: Instant) {
        if !self.0.cancel.is_cancelled() && self.0.started.set(now).is_ok() {
            tracing::info!("host update announced; waiting for the host to come back");
            self.0.announced.notify_waiters();
        }
    }

    pub(crate) async fn wait_for_disconnect_grace(&self) {
        loop {
            let announced = self.0.announced.notified();
            if let Some(started) = self.started_at() {
                tokio::time::sleep(DISCONNECT_GRACE.saturating_sub(started.elapsed())).await;
                return;
            }
            announced.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::performance::PerformanceMonitor;
    use crate::features::stream_control::controller::handle::{
        ControlEndpoints, StreamControlHandle,
    };
    use crate::media::{ConnectionMediaOptions, LocalDisplayInfo};
    use crate::protocol::{host_event, peer};

    #[test]
    fn a_reused_connection_observes_only_the_current_viewers_host_events() -> anyhow::Result<()> {
        let profile = ConnectionMediaOptions::default().resolve(LocalDisplayInfo::FALLBACK)?;
        let (control, _, _) = StreamControlHandle::new(
            profile,
            PerformanceMonitor::new(""),
            ControlEndpoints::watching(),
            peer::hello(&[]),
        );
        let event = host_event::encode(host_event::kind::UPDATING, "");
        let cancel = CancellationToken::new();
        control.handle_protocol_message(&event)?;
        assert!(control.remote_upgrade().is_none());
        control.watch_host_updates(Platform::Linux, &cancel);
        assert!(control.remote_upgrade().is_none());

        control.watch_host_updates(Platform::Windows, &cancel);
        let first = control.remote_upgrade().unwrap();
        first.retire();
        control.handle_protocol_message(&event)?;
        assert!(first.started_at().is_none());
        assert!(!cancel.is_cancelled());

        control.watch_host_updates(Platform::Windows, &cancel);
        let second = control.remote_upgrade().unwrap();
        control.handle_protocol_message(&event)?;
        assert!(second.started_at().is_some());
        assert!(first.started_at().is_none());

        control.watch_host_updates(Platform::Windows, &cancel);
        cancel.cancel();
        control.handle_protocol_message(&event)?;
        assert!(control.remote_upgrade().unwrap().started_at().is_none());
        Ok(())
    }

    #[tokio::test]
    async fn repeated_announcements_keep_the_first_disconnect_deadline() {
        let upgrade =
            RemoteUpgrade::for_target(Platform::Windows, &CancellationToken::new()).unwrap();
        let now = Instant::now();
        let first = now - Duration::from_secs(21);
        upgrade.host_updating(first);
        upgrade.host_updating(now);
        assert_eq!(upgrade.started_at(), Some(first));
        tokio::time::timeout(Duration::from_secs(1), upgrade.wait_for_disconnect_grace())
            .await
            .expect("the original grace period has elapsed");
    }
}
