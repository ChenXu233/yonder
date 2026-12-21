//! Wake-on-LAN registration and local delivery shared by controllers and relays.
use crate::i18n::t;
use anyhow::{Result, ensure};
use farwing_protocol::api::{WolInfoRequest, WolTarget};
use farwing_protocol::realtime::{Envelope, types};
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, SocketAddrV4};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    mac: [u8; 6],
    ip: Ipv4Addr,
    prefix: u8,
}

/// A physical IPv4 address. Supply the inventory in route preference order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub index: u32,
    pub name: String,
    pub mac: [u8; 6],
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub default_metric: Option<u64>,
}
impl Interface {
    pub fn registration(&self) -> LanInfo {
        LanInfo::new(self.mac, self.ip, self.prefix)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanInfo {
    pub mac: String,
    pub inner_ip: String,
    pub subnet_mask: String,
}

impl LanInfo {
    /// Register a physical interface with a host address and a /1 to /30 prefix.
    pub fn new(mac: [u8; 6], ip: Ipv4Addr, prefix: u8) -> Self {
        Self {
            mac: mac
                .iter()
                .map(|v| format!("{v:02X}"))
                .collect::<Vec<_>>()
                .join(":"),
            inner_ip: ip.to_string(),
            subnet_mask: mask(prefix).to_string(),
        }
    }
}

impl From<LanInfo> for WolInfoRequest {
    fn from(info: LanInfo) -> Self {
        Self {
            mac: info.mac,
            inner_ip: info.inner_ip,
            subnet_mask: info.subnet_mask,
        }
    }
}

#[derive(Default)]
pub struct Sent {
    pub attempted: u32,
    pub sent: u32,
}

fn mac(value: &str) -> Result<[u8; 6]> {
    ensure!(value.len() <= 17, "invalid MAC address length");
    let text = value.replace([':', '-'], "");
    ensure!(
        text.len() == 12 && text.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid MAC address format"
    );
    let mut result = [0; 6];
    for (i, part) in result.iter_mut().enumerate() {
        *part = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)?;
    }
    ensure!(
        result != [0; 6] && result[0] & 1 == 0,
        "expected a unicast MAC address"
    );
    Ok(result)
}

fn mask(prefix: u8) -> Ipv4Addr {
    Ipv4Addr::from(u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0))
}

pub fn valid_ip(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_link_local()
}

impl Target {
    pub fn parse(push: &Envelope) -> Result<Option<Self>> {
        if push.kind != types::WOL_WAKE {
            return Ok(None);
        }
        let target = push
            .data
            .get("target")
            .filter(|v| v.is_object())
            .ok_or_else(|| anyhow::anyhow!("missing Wake-on-LAN target"))?;
        let target = WolTarget::deserialize(target)
            .map_err(|_| anyhow::anyhow!("invalid Wake-on-LAN target fields"))?;
        Self::from_wire(&target).map(Some)
    }

    /// A target reported by the server (`wol.wake` or a power receipt).
    pub fn from_wire(target: &WolTarget) -> Result<Self> {
        ensure!(
            target.inner_ip.len() <= 64 && target.subnet_mask.len() <= 64,
            "invalid Wake-on-LAN target fields"
        );
        let ip: Ipv4Addr = target.inner_ip.parse()?;
        let mask_value: Ipv4Addr = target.subnet_mask.parse()?;
        let bits = u32::from(mask_value);
        let prefix = bits.leading_ones() as u8;
        ensure!(
            (1..=30).contains(&prefix) && mask(prefix) == mask_value && valid_ip(ip),
            "invalid Wake-on-LAN address or subnet mask"
        );
        let host = u32::from(ip) & !bits;
        ensure!(host != 0 && host != !bits, "expected a subnet host address");
        Ok(Self {
            mac: mac(&target.mac)?,
            ip,
            prefix,
        })
    }

    fn matches(&self, ip: Ipv4Addr, prefix: u8) -> bool {
        prefix == self.prefix
            && (u32::from(ip) & u32::from(mask(prefix)))
                == (u32::from(self.ip) & u32::from(mask(prefix)))
    }

    fn packet(&self) -> [u8; 102] {
        let mut data = [0xff; 102];
        for part in data[6..].chunks_exact_mut(6) {
            part.copy_from_slice(&self.mac);
        }
        data
    }

    fn destinations(&self) -> [SocketAddrV4; 6] {
        let broadcast = Ipv4Addr::from(u32::from(self.ip) | !u32::from(mask(self.prefix)));
        [
            SocketAddrV4::new(Ipv4Addr::BROADCAST, 0),
            SocketAddrV4::new(Ipv4Addr::BROADCAST, 7),
            SocketAddrV4::new(Ipv4Addr::BROADCAST, 9),
            SocketAddrV4::new(broadcast, 0),
            SocketAddrV4::new(broadcast, 7),
            SocketAddrV4::new(broadcast, 9),
        ]
    }

    /// Interfaces are ordered by route preference. The platform binds its
    /// socket to the first exact subnet match and may check relay permission
    /// before each write. The send callback runs on a blocking thread.
    pub async fn send<I: Send + 'static>(
        self,
        interfaces: impl IntoIterator<Item = I>,
        address: impl Fn(&I) -> (Ipv4Addr, u8),
        send: impl FnOnce(&I, &[u8; 102], &[SocketAddrV4]) -> Result<Sent> + Send + 'static,
    ) -> Result<Sent> {
        let interface = interfaces
            .into_iter()
            .find(|i| {
                let (ip, prefix) = address(i);
                self.matches(ip, prefix)
            })
            .ok_or_else(|| anyhow::anyhow!(t().features.wol_subnet_mismatch))?;
        tokio::task::spawn_blocking(move || send(&interface, &self.packet(), &self.destinations()))
            .await
            .map_err(|_| anyhow::anyhow!(t().features.wol_send_interrupted))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 0xaf];

    fn receipt() -> WolTarget {
        WolTarget {
            mac: "02:00:00:00:00:AF".into(),
            inner_ip: "192.0.2.42".into(),
            subnet_mask: "255.255.255.128".into(),
        }
    }

    #[test]
    fn registration_and_wake_use_the_same_lan_address() -> Result<()> {
        let info = LanInfo::new(MAC, Ipv4Addr::new(192, 0, 2, 42), 25);
        let request = serde_json::to_value(WolInfoRequest::from(info))?;
        assert_eq!(request, json!(receipt()));
        let target = Target::from_wire(&receipt())?;
        assert_eq!(target.mac, MAC);
        let push = Envelope::new(types::WOL_WAKE, json!({ "target": request }));
        assert_eq!(Target::parse(&push)?, Some(target));
        Ok(())
    }

    #[test]
    fn reject_invalid_wake_targets_at_the_wire_boundary() {
        for ip in ["192.0.2.0", "192.0.2.127", "127.0.0.1", "169.254.42.1"] {
            assert!(
                Target::from_wire(&WolTarget {
                    inner_ip: ip.into(),
                    ..receipt()
                })
                .is_err()
            );
        }
        for mask in ["255.0.255.0", "255.255.255.254", "0.0.0.0"] {
            assert!(
                Target::from_wire(&WolTarget {
                    subnet_mask: mask.into(),
                    ..receipt()
                })
                .is_err()
            );
        }
        for mac in ["00:00:00:00:00:00", "01:00:00:00:00:42", "invalid"] {
            assert!(
                Target::from_wire(&WolTarget {
                    mac: mac.into(),
                    ..receipt()
                })
                .is_err()
            );
        }
    }

    #[tokio::test]
    async fn send_uses_the_first_matching_subnet_and_both_broadcasts() -> Result<()> {
        let target = Target::from_wire(&receipt())?;
        let adapters = [
            (Ipv4Addr::new(192, 0, 2, 1), 24),
            (Ipv4Addr::new(192, 0, 2, 129), 25),
            (Ipv4Addr::new(192, 0, 2, 7), 25),
            (Ipv4Addr::new(192, 0, 2, 8), 25),
        ];
        let sent = target
            .send(
                adapters,
                |i| *i,
                move |interface, packet, destinations| {
                    assert_eq!(*interface, adapters[2]);
                    assert_eq!(packet[..6], [0xff; 6]);
                    assert_eq!(packet[6..], MAC.repeat(16));
                    let directed = Ipv4Addr::new(192, 0, 2, 127);
                    assert_eq!(
                        destinations[..3],
                        [0, 7, 9].map(|p| SocketAddrV4::new(Ipv4Addr::BROADCAST, p))
                    );
                    assert_eq!(
                        destinations[3..],
                        [0, 7, 9].map(|p| SocketAddrV4::new(directed, p))
                    );
                    Ok(Sent {
                        attempted: 6,
                        sent: 4,
                    })
                },
            )
            .await?;
        assert_eq!((sent.attempted, sent.sent), (6, 4));
        let result = target
            .send(
                adapters[..2].iter().copied(),
                |i| *i,
                |_, _, _| panic!("submitted packets without a matching network"),
            )
            .await;
        assert!(
            matches!(result, Err(error) if error.to_string() == t().features.wol_subnet_mismatch)
        );
        Ok(())
    }
}
