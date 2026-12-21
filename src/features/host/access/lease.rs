//! A participant's native device owner and media capability cache.
use super::*;

impl std::ops::Deref for SessionLease {
    type Target = Lease;
    fn deref(&self) -> &Lease {
        &self.lease
    }
}

impl std::ops::Deref for Lease {
    type Target = runtime::Lease<Setup>;
    fn deref(&self) -> &Self::Target {
        self.shared()
    }
}

impl Lease {
    pub(crate) fn shared(&self) -> &runtime::Lease<Setup> {
        &self.shared
    }

    fn with_lease(&self, shared: runtime::Lease<Setup>) -> Self {
        Self {
            handle: self.handle.clone(),
            shared,
        }
    }

    pub(crate) fn host(&self) -> Handle {
        self.handle.clone()
    }
    pub(crate) fn for_assistance(&self) -> Self {
        self.with_lease(self.shared.for_assistance())
    }
    pub(crate) fn with_grants(&self, grants: Vec<String>) -> Self {
        self.with_lease(self.shared.with_grants(grants))
    }
    pub(crate) fn with_limit(&self, limit: Option<&[String]>) -> Self {
        self.with_lease(self.shared.with_limit(limit))
    }
    pub(crate) fn with_cancellation(&self, stop: tokio_util::sync::CancellationToken) -> Self {
        self.with_lease(self.shared.with_cancellation(stop))
    }
    pub(crate) fn begin_stream(&self, track: usize) -> anyhow::Result<Self> {
        Ok(self.with_lease(self.shared.begin_stream(track)?))
    }
    pub(crate) fn peer_lease(&self) -> anyhow::Result<SessionLease> {
        let guard = self.shared.peer_lease()?;
        Ok(SessionLease {
            lease: self.with_lease((*guard).clone()),
            _guard: guard,
        })
    }

    pub(crate) async fn prepare_media(
        &self,
        screen: capture::Screen,
        gpu_compatibility: bool,
    ) -> anyhow::Result<Arc<super::super::desktop::Capabilities>> {
        self.shared()
            .prepare_media(self.handle.media.clone(), screen, gpu_compatibility)
            .await
    }

    pub(crate) fn diagnostic_input(&self) -> crate::diagnostics::bundle::Input {
        let status = self.handle.status();
        crate::diagnostics::bundle::Input {
            summary: serde_json::json!({"host": status, "source": "remote_host"}),
            private_values: vec![self.display_scope().to_owned()],
        }
    }
}
