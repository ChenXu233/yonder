//! Incoming direct access grants, scoped to the device accepting the connection.
use super::{FRIEND_DEVICES, Store, cached, device_id_of, keep, keyed, now, read};
use crate::i18n::t;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// A device that may connect to this one without an access code
/// (`docs/access-model.md` §2.2), over the server or directly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub device_id: String,
    pub public_key: String,
    pub name: String,
    /// What the device may do here (always includes viewing).
    #[serde(default)]
    pub grants: Vec<String>,
    #[serde(default)]
    pub trusted_at: i64,
    #[serde(default)]
    pub last_seen: i64,
    /// Both users agreed to pair: it trusts this device too.
    #[serde(default)]
    pub paired: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Trusted {
    #[serde(default)]
    devices: Vec<TrustedDevice>,
}

const TRUSTED: &str = "trusted_devices.json";

/// `grants` with viewing, normalised.
pub fn with_view(grants: &[String]) -> Vec<String> {
    let mut grants = grants.to_vec();
    grants.push(farwing_protocol::caps::VIEW.to_owned());
    farwing_protocol::caps::normalize(&grants)
}

impl Store {
    fn load_trusted(&self) -> Result<(PathBuf, Trusted)> {
        let path = self.file(TRUSTED)?;
        let mut trusted: Trusted = read(&path)?;
        trusted
            .devices
            .retain(|device| keyed(&device.device_id, &device.public_key));
        Ok((path, trusted))
    }

    /// The devices this one trusts.
    pub fn trusted(&self) -> Vec<TrustedDevice> {
        if let Some(devices) = cached(&self.0.trusted) {
            return devices;
        }
        let _guard = self.guard();
        let devices = self
            .load_trusted()
            .map(|(_, t)| t.devices)
            .unwrap_or_else(|error| {
                tracing::warn!(error = %format!("{error:#}"), "trusted devices unavailable");
                Vec::new()
            });
        keep(&self.0.trusted, devices.clone());
        devices
    }

    /// Whether this device trusts any other. A change shows at once: the read
    /// is kept for a moment and dropped by every write.
    pub fn has_trusted(&self) -> bool {
        !self.trusted().is_empty()
    }

    /// Whether the device holding `public_key` is no longer trusted. A failed
    /// read (which lists nobody) does not count.
    pub fn no_longer_trusted(&self, public_key: &str) -> bool {
        let Some(id) = device_id_of(public_key) else {
            return false;
        };
        if self.trusted().iter().any(|d| d.device_id == id) {
            return false;
        }
        let _guard = self.guard();
        self.load_trusted()
            .is_ok_and(|(_, t)| !t.devices.iter().any(|d| d.device_id == id))
    }

    /// The trusted device holding `public_key`.
    pub fn find_trusted(&self, public_key: &str) -> Option<TrustedDevice> {
        let id = device_id_of(public_key)?;
        self.trusted().into_iter().find(|d| d.device_id == id)
    }

    /// Trust a device (or replace what it may do).
    pub fn save_trusted(&self, device: TrustedDevice) -> Result<()> {
        let _guard = self.guard();
        anyhow::ensure!(
            keyed(&device.device_id, &device.public_key),
            "{}",
            t().session.device_key_mismatch
        );
        let (path, mut trusted) = self.load_trusted()?;
        trusted.devices.retain(|d| d.device_id != device.device_id);
        trusted.devices.push(device);
        self.write(&path, &trusted)
    }

    /// Replace the whole list (the background service's, on uninstallation).
    pub fn replace_trusted(&self, devices: Vec<TrustedDevice>) -> Result<()> {
        let _guard = self.guard();
        let (path, mut trusted) = self.load_trusted()?;
        trusted.devices = devices
            .into_iter()
            .filter(|device| keyed(&device.device_id, &device.public_key))
            .collect();
        self.write(&path, &trusted)
    }

    /// Stop trusting `device_id`. Returns how many records were removed.
    pub fn remove_trusted(&self, device_id: &str) -> Result<usize> {
        let _guard = self.guard();
        let (path, mut trusted) = self.load_trusted()?;
        let before = trusted.devices.len();
        trusted.devices.retain(|d| d.device_id != device_id);
        let removed = before - trusted.devices.len();
        if removed > 0 {
            self.write(&path, &trusted)?;
        }
        Ok(removed)
    }

    /// Replace what a trusted device may do.
    pub fn set_trusted_grants(&self, device_id: &str, grants: &[String]) -> Result<bool> {
        let _guard = self.guard();
        let (path, mut trusted) = self.load_trusted()?;
        let mut changed = false;
        for device in trusted
            .devices
            .iter_mut()
            .filter(|d| d.device_id == device_id)
        {
            device.grants = with_view(grants);
            changed = true;
        }
        if changed {
            self.write(&path, &trusted)?;
        }
        Ok(changed)
    }

    /// Record a connection of a trusted device.
    pub fn touch_trusted(&self, public_key: &str) {
        let Some(id) = device_id_of(public_key) else {
            return;
        };
        let _guard = self.guard();
        let result = (|| -> Result<()> {
            let (path, mut trusted) = self.load_trusted()?;
            let Some(device) = trusted.devices.iter_mut().find(|d| d.device_id == id) else {
                return Ok(());
            };
            device.last_seen = now();
            self.write(&path, &trusted)
        })();
        if let Err(error) = result {
            tracing::warn!(error = %format!("{error:#}"), "trusted device record not updated");
        }
    }
}

// ---------------------------------------------------------- friend devices

/// A friend's device that may control this one, as the server last said
/// (`docs/access-model.md` §2.2: friends over direct connections).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FriendDevice {
    pub device_id: String,
    pub public_key: String,
    pub alias: String,
    pub user_id: String,
    pub nickname: String,
    /// What the friend may do on this device.
    pub grants: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct FriendDevices {
    #[serde(default)]
    user_id: String,
    #[serde(default)]
    host_device_id: String,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    devices: Vec<FriendDevice>,
}

/// How long a cached friend grant stays usable without the server.
const FRIEND_CACHE_TTL_S: i64 = 7 * 24 * 3600;

impl Store {
    /// Cache who among the account's friends may control this device.
    pub fn save_friend_devices(
        &self,
        user_id: &str,
        host_device_id: &str,
        devices: Vec<FriendDevice>,
    ) {
        let devices = devices
            .into_iter()
            .filter(|d| keyed(&d.device_id, &d.public_key))
            .filter_map(|mut d| {
                d.grants = farwing_protocol::caps::normalize(&d.grants);
                (!d.grants.is_empty()).then_some(d)
            })
            .collect::<Vec<_>>();
        let _guard = self.guard();
        let result = self.file(FRIEND_DEVICES).and_then(|path| {
            self.write(
                &path,
                &FriendDevices {
                    user_id: user_id.to_owned(),
                    host_device_id: host_device_id.to_owned(),
                    updated_at: now(),
                    devices,
                },
            )
        });
        if let Err(error) = result {
            tracing::warn!(error = %format!("{error:#}"), "friend device cache not saved");
        }
    }

    /// The cached friend devices that may control `host_device_id` of
    /// `user_id`; empty when the cache is for another account or too old.
    pub fn friend_devices(&self, user_id: &str, host_device_id: &str) -> Vec<FriendDevice> {
        if user_id.is_empty() {
            return Vec::new();
        }
        let _guard = self.guard();
        self.file(FRIEND_DEVICES)
            .and_then(|path| read::<FriendDevices>(&path))
            .ok()
            .filter(|cache| {
                cache.user_id == user_id
                    && cache.host_device_id == host_device_id
                    && now() - cache.updated_at < FRIEND_CACHE_TTL_S
            })
            .map(|cache| cache.devices)
            .unwrap_or_default()
    }

    /// The cached friend device holding `public_key`.
    pub fn friend_device(
        &self,
        user_id: &str,
        host_device_id: &str,
        public_key: &str,
    ) -> Option<FriendDevice> {
        self.friend_devices(user_id, host_device_id)
            .into_iter()
            .find(|d| d.public_key == public_key)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{key, scratch};
    use super::*;

    fn trusted_device(n: u8) -> TrustedDevice {
        TrustedDevice {
            device_id: device_id_of(&key(n)).unwrap(),
            public_key: key(n),
            name: format!("PC{n}"),
            grants: vec!["view".into()],
            trusted_at: 1,
            last_seen: 0,
            paired: false,
        }
    }

    #[test]
    fn trusted_devices_are_keyed_by_the_derived_id() -> Result<()> {
        let (dir, store) = scratch();
        let mut stale = trusted_device(1);
        stale.device_id = "stale0000000000x".into();
        assert!(store.save_trusted(stale).is_err());
        store.save_trusted(trusted_device(1))?;
        let devices = store.trusted();
        assert_eq!(devices[0].device_id, device_id_of(&key(1)).unwrap());
        let id = &devices[0].device_id;
        assert!(store.set_trusted_grants(id, &["control".into(), "bogus".into()])?);
        assert_eq!(
            store.find_trusted(&key(1)).unwrap().grants,
            ["view", "control"]
        );
        assert_eq!(store.remove_trusted(id)?, 1);
        assert!(store.trusted().is_empty());
        assert!(store.no_longer_trusted(&key(1)));
        std::fs::write(dir.join("trusted_devices.json"), b"{")?;
        assert!(!store.no_longer_trusted(&key(1)));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn friend_grants_are_scoped_to_the_account_and_host() -> Result<()> {
        let (dir, store) = scratch();
        let friend = FriendDevice {
            public_key: key(1),
            device_id: device_id_of(&key(1)).unwrap(),
            grants: vec!["control".into(), "unknown".into()],
            ..FriendDevice::default()
        };
        let mismatch = FriendDevice {
            public_key: key(2),
            ..friend.clone()
        };
        store.save_friend_devices("owner", "host", vec![friend, mismatch]);
        let devices = store.friend_devices("owner", "host");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].grants, ["control"]);
        assert!(store.friend_devices("other", "host").is_empty());
        assert!(store.friend_devices("owner", "other").is_empty());
        store.clear_own_devices();
        assert!(!dir.join("friend_devices.json").exists());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
