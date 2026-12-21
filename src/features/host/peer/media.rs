//! Access to the Windows host resources behind one video track.
use crate::features::host::{Lease, bandwidth, forwarding};
use crate::media::{capture, publish::encode_group::REGISTRY};
use crate::platform::windows::host_service::activity;
use farwing_client_core::media::publish::{ActiveEncoding, encode_group::Registry};
use farwing_client_core::session::host::peer::media::Access;
use std::sync::Arc;

impl Access for Lease {
    type Activity = activity::Work;
    fn activity(&self) -> Self::Activity {
        activity::Work::new()
    }
    fn frame(&self) {
        self.shared().frame();
    }
    fn fail_stream(&self, message: String) {
        self.shared().fail(message);
    }
    fn encoder(
        &self,
        implementation: i32,
        maximum: (u32, u32),
        source: &capture::Source,
        name: &str,
    ) {
        self.shared().encoder(implementation, maximum, source, name);
    }
    fn video(&self, encoding: Option<ActiveEncoding>) {
        self.shared().video(encoding);
    }
    fn remembered_bandwidth(&self, route: &str) -> Option<u32> {
        bandwidth::HISTORY.remembered(&self.shared().controller_device(), route)
    }
    fn set_virtual_hdr(&self, identity: &str, enabled: bool) -> anyhow::Result<bool> {
        crate::platform::display::topology::set_virtual_hdr(identity, enabled)
    }
    fn registry(&self) -> &Arc<Registry> {
        &REGISTRY
    }
    fn wake_forwarding(&self) {
        forwarding::wake();
    }
}
