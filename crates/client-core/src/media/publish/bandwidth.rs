//! The bandwidth each controller device reached in its last session over
//! each kind of route, so the next session starts near it instead of at a
//! fixed fraction of the tier (`docs/protocol/v2-design.md` §6, start
//! bitrate). A laptop last seen on the local network must not start a
//! session across the internet at the local network's rate: its first
//! keyframe would flood the slower link.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_AGE_SECONDS: i64 = 7 * 24 * 3600;
const ENTRIES: usize = 64;
/// Sessions shorter than this did not converge.
pub const MIN_SESSION: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    devices: BTreeMap<String, Entry>,
    /// The tier automatic quality settled at with each device.
    #[serde(default)]
    settled: BTreeMap<String, Settled>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Settled {
    tier: crate::media::geometry::Tier,
    saved_at: i64,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Entry {
    bps: u32,
    saved_at: i64,
}

/// Where `device` was reached over `route` (`LAN`, `P2P`, `relay`).
fn key(device: &str, route: &str) -> String {
    format!("{device}@{route}")
}

pub struct History {
    path: Box<dyn Fn() -> Option<std::path::PathBuf> + Send + Sync>,
    writing: std::sync::Mutex<()>,
}
impl History {
    pub fn new(path: impl Fn() -> Option<std::path::PathBuf> + Send + Sync + 'static) -> Self {
        Self {
            path: Box::new(path),
            writing: std::sync::Mutex::new(()),
        }
    }

    fn read(&self) -> Store {
        (self.path)()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// The last estimate for `device` over `route`, if recent.
    pub fn remembered(&self, device: &str, route: &str) -> Option<u32> {
        if device.is_empty() {
            return None;
        }
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now().timestamp();
        self.read()
            .devices
            .get(&key(device, route))
            .filter(|entry| now - entry.saved_at < MAX_AGE_SECONDS && entry.bps > 0)
            .map(|entry| entry.bps)
    }

    /// Record the estimate a session with `device` over `route` converged to.
    pub fn remember(&self, device: &str, route: &str, bps: u32) {
        if device.is_empty() || bps == 0 {
            return;
        }
        let Some(path) = (self.path)() else {
            return;
        };
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = self.read();
        let now = chrono::Utc::now().timestamp();
        store
            .devices
            .retain(|_, entry| now - entry.saved_at < MAX_AGE_SECONDS);
        store
            .devices
            .insert(key(device, route), Entry { bps, saved_at: now });
        while store.devices.len() > ENTRIES {
            let oldest = store
                .devices
                .iter()
                .min_by_key(|(_, entry)| entry.saved_at)
                .map(|(device, _)| device.clone());
            match oldest {
                Some(device) => store.devices.remove(&device),
                None => break,
            };
        }
        let result = (|| -> anyhow::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, serde_json::to_vec(&store)?)?;
            Ok(())
        })();
        if let Err(error) = result {
            tracing::debug!(%error, "bandwidth memory could not be saved");
        }
    }

    /// The tier automatic quality settled at in the last session with
    /// `device`, if recent: the next one starts there.
    pub fn remembered_tier(&self, device: &str) -> Option<crate::media::geometry::Tier> {
        if device.is_empty() {
            return None;
        }
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now().timestamp();
        self.read()
            .settled
            .get(device)
            .filter(|entry| now - entry.saved_at < MAX_AGE_SECONDS)
            .map(|entry| entry.tier)
    }

    /// Record the tier automatic quality settled at with `device`.
    pub fn remember_tier(&self, device: &str, tier: crate::media::geometry::Tier) {
        if device.is_empty() {
            return;
        }
        let Some(path) = (self.path)() else {
            return;
        };
        let _guard = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut store = self.read();
        let now = chrono::Utc::now().timestamp();
        store
            .settled
            .retain(|_, entry| now - entry.saved_at < MAX_AGE_SECONDS);
        store.settled.insert(
            device.to_owned(),
            Settled {
                tier,
                saved_at: now,
            },
        );
        while store.settled.len() > ENTRIES {
            let oldest = store
                .settled
                .iter()
                .min_by_key(|(_, entry)| entry.saved_at)
                .map(|(device, _)| device.clone());
            match oldest {
                Some(device) => store.settled.remove(&device),
                None => break,
            };
        }
        let result = (|| -> anyhow::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, serde_json::to_vec(&store)?)?;
            Ok(())
        })();
        if let Err(error) = result {
            tracing::debug!(%error, "automatic tier memory could not be saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::geometry::Tier;

    #[test]
    fn estimates_stay_on_the_same_route_and_tiers_follow_the_device() {
        let path =
            std::env::temp_dir().join(format!("farwing-rates-{}.json", uuid::Uuid::new_v4()));
        let store = History::new({
            let path = path.clone();
            move || Some(path.clone())
        });
        store.remember("viewer", "LAN", 12_000_000);
        store.remember("viewer", "relay", 1_500_000);
        store.remember_tier("viewer", Tier::P720);
        assert_eq!(store.remembered("viewer", "LAN"), Some(12_000_000));
        assert_eq!(store.remembered("viewer", "relay"), Some(1_500_000));
        assert_eq!(store.remembered("viewer", "P2P"), None);
        assert_eq!(store.remembered("other", "LAN"), None);
        assert_eq!(store.remembered_tier("viewer"), Some(Tier::P720));
        std::fs::remove_file(path).unwrap();
    }
}
