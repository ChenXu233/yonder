//! Windows resources paired with the shared host access runtime.
use super::{capture, settings};
use crate::i18n::t;
pub(crate) use farwing_client_core::features::host::access::AccessRequest;
use farwing_client_core::features::host::access::runtime;
pub(crate) use farwing_client_core::session::host::observer::RemoteAction;
use std::sync::Arc;
type Setup = super::wol::setup::Status;
pub(crate) type Status = runtime::Status<Setup>;

mod lease;
mod owner;

#[derive(Clone)]
pub(crate) struct Handle {
    shared: runtime::Handle<Setup>,
    pub(crate) wol_setup: super::wol::setup::Handle,
    media: Arc<super::desktop::Cache>,
    store: Option<settings::Store>,
    account: String,
}

impl std::ops::Deref for Handle {
    type Target = runtime::Handle<Setup>;
    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl Default for Handle {
    fn default() -> Self {
        Self::new(String::new(), false)
    }
}

impl Handle {
    fn new(scope: String, guest: bool) -> Self {
        Self {
            shared: runtime::Handle::new(
                scope,
                guest,
                super::assist::handle(),
                runtime::Hooks {
                    managed: crate::platform::windows::host_service::resident::managed,
                    has_trusted: crate::transport::direct::store::has_trusted,
                    set_forwarding_mode: super::forwarding::set_mode,
                },
            ),
            wol_setup: Default::default(),
            media: Arc::default(),
            store: None,
            account: String::new(),
        }
    }

    pub(crate) fn bind_account(&mut self, account: String) {
        self.account = account;
    }
    /// The account generation the resident checks on management requests.
    pub(crate) fn account_generation(&self) -> String {
        self.account.clone()
    }
    pub(crate) async fn prepare_startup(
        &self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> anyhow::Result<()> {
        if crate::platform::windows::host_service::resident::managed() {
            return Ok(());
        }
        tokio::task::spawn_blocking(super::displays::recovery::recover_abandoned).await??;
        let screens = capture::screens()?;
        let Some(screen) = screens
            .iter()
            .find(|s| s.primary)
            .or(screens.first())
            .cloned()
        else {
            return Ok(());
        };
        let owner = self.clone();
        self.media
            .prepare(
                screen,
                self.encoding_settings().gpu_compatibility,
                move || !cancel.is_cancelled() && owner.active(),
            )
            .await?;
        Ok(())
    }
    pub(crate) async fn invalidate_media(&self) {
        self.media.invalidate().await;
    }

    pub(crate) fn capabilities(&self) -> Option<Arc<super::desktop::Capabilities>> {
        self.media.snapshot()
    }

    pub(crate) async fn apply_remote(
        &self,
        capabilities: Option<super::desktop::Capabilities>,
        status: Status,
        settings: settings::HostSettings,
        assistance: super::assist::Snapshot,
    ) {
        self.media.replace(capabilities).await;
        self.shared.apply_remote(status, settings, assistance);
    }

    pub(crate) fn lease(&self, request: &AccessRequest) -> Lease {
        Lease {
            handle: self.clone(),
            shared: self.shared.lease(request),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Lease {
    handle: Handle,
    shared: runtime::Lease<Setup>,
}

/// The guard owns this participant. Cloning a callback lease never extends it.
pub(crate) struct SessionLease {
    lease: Lease,
    _guard: runtime::SessionLease<Setup>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_protocol::caps::CONTROL;

    fn allowed() -> (Handle, Lease) {
        let handle = Handle::default();
        handle.set_allowed(true);
        let request = handle.subscribe().borrow().unwrap();
        let lease = handle
            .lease(&request)
            .with_grants(vec!["view".into(), CONTROL.into()]);
        (handle, lease)
    }

    #[test]
    fn revoked_lease_stops_its_transport_feedback_only() {
        use crate::media::publish::sending::config;
        use farwing_net::send::{Bounds, Transport};
        use std::time::Duration;
        use tokio_util::sync::CancellationToken;

        let bounds = Bounds {
            reservation: 300_000,
            maximum: 8_000_000,
            initial: 2_000_000,
            probe: 8_000_000,
        };
        let (handle, lease) = allowed();
        let host = Transport::for_owner(
            Arc::new(move || lease.requested()),
            CancellationToken::new(),
            bounds,
            config(),
        );
        let call = CancellationToken::new();
        let owner = call.clone();
        let other = Transport::for_owner(
            Arc::new(move || !owner.is_cancelled()),
            call,
            bounds,
            config(),
        );

        let before = Duration::from_millis(10);
        let after = Duration::from_millis(20);
        host.remote_report(0, before);
        handle.retire();
        host.remote_report(0, after);
        other.remote_report(0, after);
        assert_eq!(host.round_trip(), Some(before));
        assert_eq!(other.round_trip(), Some(after));
    }
}
