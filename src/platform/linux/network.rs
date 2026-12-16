//! Linux LAN inventory and route changes for direct sessions and NAT discovery.
use anyhow::Result;
use farwing_net::nat::Network;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

pub(crate) struct Interface {
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

pub(crate) fn inventory() -> Result<Vec<Interface>> {
    let mut result = Vec::new();
    let mut first = std::ptr::null_mut();
    // SAFETY: getifaddrs initializes a linked list on success. All addresses
    // are copied before freeing that list, after checking their address family.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut current = first;
        while let Some(entry) = current.as_ref() {
            current = entry.ifa_next;
            if entry.ifa_flags & (libc::IFF_UP | libc::IFF_LOOPBACK) as u32 != libc::IFF_UP as u32
                || entry.ifa_addr.is_null()
                || entry.ifa_netmask.is_null()
                || (*entry.ifa_addr).sa_family != libc::AF_INET as u16
                || (*entry.ifa_netmask).sa_family != libc::AF_INET as u16
            {
                continue;
            }
            let ip = (*entry.ifa_addr.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr;
            let mask = (*entry.ifa_netmask.cast::<libc::sockaddr_in>())
                .sin_addr
                .s_addr;
            result.push(Interface {
                ip: Ipv4Addr::from(ip.to_ne_bytes()),
                prefix: mask.count_ones() as u8,
            });
        }
        libc::freeifaddrs(first);
    }
    Ok(result)
}

pub(crate) fn lan_ipv4_addresses() -> Vec<Ipv4Addr> {
    inventory()
        .unwrap_or_default()
        .into_iter()
        .map(|iface| iface.ip)
        .collect()
}

pub(crate) struct Delivery {
    pub sent: u32,
}

pub(crate) fn send(
    iface: &Interface,
    packet: &[u8],
    destinations: &[SocketAddrV4],
    active: impl Fn() -> bool,
) -> Result<Delivery> {
    let socket = UdpSocket::bind((iface.ip, 0))?;
    socket.set_broadcast(true)?;
    let mut sent = 0;
    for dst in destinations {
        if !active() {
            break;
        }
        if socket.send_to(packet, dst).is_ok() {
            sent += 1;
        }
    }
    Ok(Delivery { sent })
}

// UDP connect performs local route selection without sending a packet.
fn source(bind: &str, destination: &str) -> Option<IpAddr> {
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(destination).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

fn default_gateway(routes: &str) -> Option<Ipv4Addr> {
    routes
        .lines()
        .filter_map(|row| {
            let mut fields = row.split_whitespace();
            let _interface = fields.next()?;
            if fields.next()? != "00000000" {
                return None;
            }
            let ip = u32::from_str_radix(fields.next()?, 16).ok()?;
            let flags = u32::from_str_radix(fields.next()?, 16).ok()?;
            let metric = fields.nth(2)?.parse::<u32>().ok()?;
            (flags & 3 == 3 && ip != 0).then_some((metric, Ipv4Addr::from(ip.to_ne_bytes())))
        })
        .min_by_key(|(metric, _)| *metric)
        .map(|(_, ip)| ip)
}

pub(crate) fn current() -> Option<Network> {
    let IpAddr::V4(local) = source("0.0.0.0:0", "8.8.8.8:53")? else {
        return None;
    };
    let gateway = std::fs::read_to_string("/proc/net/route")
        .ok()
        .and_then(|s| default_gateway(&s));
    Some(Network { local, gateway })
}

pub(crate) type Fingerprint = (Option<Network>, Option<IpAddr>);
fn fingerprint() -> Fingerprint {
    (current(), source("[::]:0", "[2001:4860:4860::8888]:53"))
}

#[derive(Default)]
pub(crate) struct Changes {
    pub notify: Notify,
}
pub(crate) struct Watcher(tokio::task::JoinHandle<()>);
impl Watcher {
    pub fn new(changes: Arc<Changes>) -> Result<Self> {
        let runtime = tokio::runtime::Handle::try_current()?;
        Ok(Self(runtime.spawn(async move {
            let mut last = fingerprint();
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let now = fingerprint();
                if now != last {
                    last = now;
                    changes.notify.notify_one();
                }
            }
        })))
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct ConnectionEvents {
    changes: Arc<Changes>,
    _watcher: Watcher,
}
impl ConnectionEvents {
    pub fn new() -> Self {
        let changes = Arc::new(Changes::default());
        let watcher = Watcher::new(changes.clone()).expect("session runs in Tokio");
        Self {
            changes,
            _watcher: watcher,
        }
    }
    pub fn path(&self) -> Option<Fingerprint> {
        Some(fingerprint())
    }
    pub async fn next(&mut self) -> farwing_client_core::session::signal::ice::NetworkEvent {
        self.changes.notify.notified().await;
        farwing_client_core::session::signal::ice::NetworkEvent::Route
    }
}

#[test]
fn route_prefers_lowest_active_default_metric() {
    let rows = "eth0 00000000 0100A8C0 0003 0 0 50
eth1 00000000 0100000A 0003 0 0 10
eth2 00000000 0200000A 0002 0 0 0";
    assert_eq!(default_gateway(rows), Some(Ipv4Addr::new(10, 0, 0, 1)));
    assert_eq!(default_gateway("lo 0000007F 00000000 0001 0 0 0"), None);
}
