//! Per-participant routing shared by the CONTROL and SESSION carriers.
pub mod channels;
pub mod cursor;
pub mod ingress;
pub mod media;
pub mod participants;
pub mod rtc;
mod runtime;
pub use runtime::{Lease, Peer, Platform};
pub mod upgrade;
use farwing_net::channel::WeakChannel;

pub type ReportTarget = tokio::sync::watch::Sender<ReportRoutes>;

#[derive(Clone, Default)]
pub struct ReportRoutes {
    pub text: Option<WeakChannel>,
    pub clipboard: i32,
    pub control: Option<WeakChannel>,
    pub handshake_complete: bool,
    pub handshake_answered: bool,
    pub revision: u64,
}
impl ReportRoutes {
    pub fn reset_hello(&mut self) {
        self.handshake_complete = false;
        self.handshake_answered = false;
        self.clipboard = 0;
    }

    pub fn received(
        &mut self,
        received: &crate::features::stream_control::publisher::Received,
    ) -> bool {
        let opened = received.handshake_complete && !self.handshake_complete;
        self.handshake_complete |= received.handshake_complete;
        if let Some(level) = received.clipboard {
            self.clipboard = level;
        }
        let changed = opened || received.refresh_state || received.clipboard.is_some();
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }
}
/// Largest datagram a route takes whole: on a local network its
/// interface's MTU (1500 at most); through the internet or a relay the IPv6
/// minimum, which tunnels, VPNs (Tailscale, WireGuard) and PPPoE carry too.
/// `FARWING_PATH_MTU` sets it for measurements.
pub fn path_mtu(route: &str, interface: impl FnOnce() -> Option<u32>) -> u64 {
    if let Some(mtu) = std::env::var("FARWING_PATH_MTU")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return mtu;
    }
    if route == "LAN" {
        u64::from(interface().unwrap_or(1500)).clamp(576, 1500)
    } else {
        1280
    }
}

#[cfg(test)]
mod tests {
    use super::path_mtu;

    #[test]
    fn each_controller_negotiates_its_own_clipboard_and_file_features() {
        use crate::features::stream_control::publisher;
        use crate::protocol::peer::{self, feature};

        let mut routes = super::ReportRoutes::default();
        let mut other = super::ReportRoutes::default();
        let receive = |routes: &mut super::ReportRoutes, names: &[&str]| {
            let frame = peer::hello_response(&peer::hello(names), 7);
            let received = publisher::receive(&frame, || panic!("no response to a reply")).unwrap();
            routes.received(&received);
            received.files.unwrap().files
        };
        assert_eq!(routes.clipboard, 0);
        assert!(receive(&mut routes, &[feature::CLIPBOARD, feature::FILES]));
        assert_eq!(routes.clipboard, 1);
        assert!(receive(
            &mut other,
            &[feature::CLIPBOARD, feature::CLIPBOARD_FILES, feature::FILES]
        ));
        assert_eq!(other.clipboard, 2);
        routes.reset_hello();
        assert_eq!(routes.clipboard, 0);
        assert!(!routes.handshake_complete);
        assert!(!receive(&mut routes, &[]));
        assert!(routes.handshake_complete);
        assert_eq!(routes.clipboard, 0);
        assert_eq!(other.clipboard, 2);
    }

    #[test]
    fn routes_beyond_the_local_network_get_the_ipv6_minimum() {
        assert_eq!(path_mtu("LAN", || Some(1500)), 1500);
        // A VPN adapter on a private address (EasyTier, Tailscale) keeps its own.
        assert_eq!(path_mtu("LAN", || Some(1380)), 1380);
        // The loopback interface reports no limit.
        assert_eq!(path_mtu("LAN", || Some(u32::MAX)), 1500);
        assert_eq!(path_mtu("LAN", || None), 1500);
        assert_eq!(path_mtu("P2P", || Some(1500)), 1280);
        assert_eq!(path_mtu("relay", || Some(1500)), 1280);
    }
}
