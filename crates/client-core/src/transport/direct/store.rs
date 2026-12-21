//! Per-profile records of direct connections and trusted devices
//! (`docs/access-model.md` §2.2), in the data directory of the process that
//! uses them:
//! - `trusted_devices.json`: devices that may connect to this one without
//!   an access code, and what they may do (host side; read by the hosting
//!   process);
//! - `known_hosts.json`: devices this one connected to: last address, short
//!   number, and whether they trust this device (controller side);
//! - `device_list.json`: the logged-in account's last device list (its own
//!   devices, and the list shown while the server is unreachable);
//! - `friend_devices.json`: the cached friend devices that may control this
//!   one, and their grants (host side).
//!
//! Every record is keyed by the device ID, which is derived from the device
//! key; a record whose ID is not its key's is dropped.
#[cfg(feature = "controller")]
use super::client::{HostHistory, HostRecord};
use crate::account::api::DeviceList;
use crate::i18n::t;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(feature = "host")]
mod hosting;
pub use farwing_protocol::crypto::local_device_id as device_id_of;
#[cfg(feature = "host")]
pub use hosting::{FriendDevice, TrustedDevice, with_view};

/// Create one store per profile. Clones share its write lock and read caches.
#[derive(Clone)]
pub struct Store(Arc<Profile>);

struct Profile {
    data_dir: Box<dyn Fn() -> Result<PathBuf> + Send + Sync>,
    lock: Mutex<()>,
    known: Mutex<Option<(Instant, Vec<KnownHost>)>>,
    #[cfg(feature = "host")]
    trusted: Mutex<Option<(Instant, Vec<TrustedDevice>)>>,
    /// What was last written to the account's device list, and when.
    device_list_written: Mutex<Option<(Vec<u8>, i64)>>,
}

impl Store {
    pub fn new(data_dir: impl Fn() -> Result<PathBuf> + Send + Sync + 'static) -> Self {
        Self(Arc::new(Profile {
            data_dir: Box::new(data_dir),
            lock: Mutex::new(()),
            known: Mutex::default(),
            #[cfg(feature = "host")]
            trusted: Mutex::default(),
            device_list_written: Mutex::default(),
        }))
    }

    fn file(&self, name: &str) -> Result<PathBuf> {
        Ok((self.0.data_dir)()?.join(name))
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.0.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write<T: Serialize>(&self, path: &Path, value: &T) -> Result<()> {
        #[cfg(feature = "host")]
        {
            *self.0.trusted.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        *self.0.known.lock().unwrap_or_else(|e| e.into_inner()) = None;
        crate::storage::write(path, value)
            .with_context(|| (t().session.file_save_failed)(&path.display().to_string()))
    }
}

fn read<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| (t().session.file_corrupt)(&path.display().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => {
            Err(error).with_context(|| (t().session.file_read_failed)(&path.display().to_string()))
        }
    }
}

/// The trusted devices and known hosts as last read, for a moment: pages
/// draw them every frame. Every write here drops them.
const READ_FOR: Duration = Duration::from_secs(1);

fn cached<T: Clone>(slot: &Mutex<Option<(Instant, T)>>) -> Option<T> {
    slot.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(at, _)| at.elapsed() < READ_FOR)
        .map(|(_, value)| value.clone())
}

fn keep<T>(slot: &Mutex<Option<(Instant, T)>>, value: T) {
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), value));
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Whether `device_id` is the ID of `public_key`.
fn keyed(device_id: &str, public_key: &str) -> bool {
    device_id_of(public_key).as_deref() == Some(device_id)
}

// ------------------------------------------------------------ known hosts

const KNOWN_HOSTS: &str = "known_hosts.json";

/// A device this one connected to (controller side).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KnownHost {
    pub device_id: String,
    pub public_key: String,
    pub name: String,
    /// The direct address that reached it last.
    #[serde(default)]
    pub address: String,
    /// Its short number on the server, when it was reached that way.
    #[serde(default)]
    pub connect_id: String,
    /// It accepted this device without an access code last time (an own
    /// device, a friend's, or one that trusts this device).
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub last_seen: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    hosts: Vec<KnownHost>,
}

impl Store {
    fn load_known(&self) -> Result<(PathBuf, Known)> {
        let path = self.file(KNOWN_HOSTS)?;
        let mut known: Known = read(&path)?;
        known
            .hosts
            .retain(|host| keyed(&host.device_id, &host.public_key));
        Ok((path, known))
    }

    /// The devices this one connected to, most recent first.
    pub fn known_hosts(&self) -> Vec<KnownHost> {
        if let Some(hosts) = cached(&self.0.known) {
            return hosts;
        }
        let _guard = self.guard();
        let mut hosts = self
            .load_known()
            .map(|(_, k)| k.hosts)
            .unwrap_or_else(|error| {
                tracing::warn!(error = %format!("{error:#}"), "known hosts unavailable");
                Vec::new()
            });
        hosts.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        keep(&self.0.known, hosts.clone());
        hosts
    }

    /// The known host with this ID.
    pub fn known_host(&self, device_id: &str) -> Option<KnownHost> {
        self.known_hosts()
            .into_iter()
            .find(|h| h.device_id == device_id)
    }

    /// Remember a successful connection to a host. Empty fields keep what was
    /// known before.
    pub fn save_known_host(&self, mut host: KnownHost) {
        if !keyed(&host.device_id, &host.public_key) {
            return;
        }
        let _guard = self.guard();
        let result = (|| -> Result<()> {
            let (path, mut known) = self.load_known()?;
            if let Some(previous) = known.hosts.iter().find(|h| h.device_id == host.device_id) {
                if host.address.is_empty() {
                    host.address = previous.address.clone();
                }
                if host.connect_id.is_empty() {
                    host.connect_id = previous.connect_id.clone();
                }
                if host.name.is_empty() {
                    host.name = previous.name.clone();
                }
            }
            host.last_seen = now();
            known.hosts.retain(|h| h.device_id != host.device_id);
            known.hosts.push(host);
            // Keep the list short: the most recent 200.
            if known.hosts.len() > 200 {
                known.hosts.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
                known.hosts.truncate(200);
            }
            self.write(&path, &known)
        })();
        if let Err(error) = result {
            tracing::warn!(error = %format!("{error:#}"), "known host not saved");
        }
    }

    /// Forget a host. Returns whether it was known.
    pub fn forget_host(&self, device_id: &str) -> Result<bool> {
        let _guard = self.guard();
        let (path, mut known) = self.load_known()?;
        let before = known.hosts.len();
        known.hosts.retain(|h| h.device_id != device_id);
        let removed = known.hosts.len() != before;
        if removed {
            self.write(&path, &known)?;
        }
        Ok(removed)
    }
}

#[cfg(feature = "controller")]
impl HostHistory for Store {
    /// What a known host said when this device reached it: whether it admits
    /// this device by its key. Unknown hosts are not added.
    fn note_host_trust(&self, device_id: &str, trusted: bool) {
        let _guard = self.guard();
        let result = (|| -> Result<()> {
            let (path, mut known) = self.load_known()?;
            let Some(host) = known.hosts.iter_mut().find(|h| h.device_id == device_id) else {
                return Ok(());
            };
            if host.trusted == trusted {
                return Ok(());
            }
            host.trusted = trusted;
            self.write(&path, &known)
        })();
        if let Err(error) = result {
            tracing::warn!(error = %format!("{error:#}"), "known host not updated");
        }
    }

    fn remember_host(&self, host: HostRecord<'_>) {
        self.save_known_host(KnownHost {
            device_id: host.device_id.to_owned(),
            public_key: host.public_key.to_owned(),
            name: host.name.to_owned(),
            address: host.address.map(ToString::to_string).unwrap_or_default(),
            connect_id: host.connect_id.unwrap_or_default().to_owned(),
            trusted: host.trusted,
            last_seen: 0,
        });
    }
}

// ------------------------------------------------------------- own devices

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OwnDevice {
    pub device_id: String,
    pub alias: String,
    pub public_key: String,
}

const DEVICE_LIST: &str = "device_list.json";

/// The account's last device list: shown at startup while the server cannot
/// be reached, and the account's own devices for direct connections.
#[derive(Serialize, Deserialize)]
struct CachedList {
    user_id: String,
    /// When the server last confirmed the list.
    #[serde(default)]
    confirmed_at: i64,
    list: DeviceList,
}

/// How long the account's device list stays usable without the server.
const OWN_CACHE_TTL_S: i64 = 7 * 24 * 3600;

const FRIEND_DEVICES: &str = "friend_devices.json";

impl Store {
    /// Keep the account's device list after a listing. Without what will have
    /// changed by then (who is online and connected); written when the devices
    /// change, else hourly to renew the confirmation. Each process that lists
    /// devices keeps its own copy: the hosting process for `own` authorisation,
    /// the user's GUI for recognising LAN hosts.
    pub fn save_device_list(&self, user_id: &str, list: &DeviceList) {
        let mut list = list.clone();
        for device in std::iter::once(&mut list.current_device)
            .chain(&mut list.devices)
            .chain(&mut list.shared)
        {
            device.status = "offline".into();
            device.participants_info.clear();
        }
        let Ok(bytes) = serde_json::to_vec(&(user_id, &list)) else {
            return;
        };
        let now = now();
        let mut written = self
            .0
            .device_list_written
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if written
            .as_ref()
            .is_some_and(|(previous, at)| previous == &bytes && now - at < 3600)
        {
            return;
        }
        let cached = CachedList {
            user_id: user_id.to_owned(),
            confirmed_at: now,
            list,
        };
        let _guard = self.guard();
        match self
            .file(DEVICE_LIST)
            .and_then(|path| self.write(&path, &cached))
        {
            Ok(()) => *written = Some((bytes, now)),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "device list cache not saved")
            }
        }
    }

    fn cached_list(&self) -> Option<CachedList> {
        let _guard = self.guard();
        self.file(DEVICE_LIST)
            .and_then(|path| read::<Option<CachedList>>(&path))
            .ok()
            .flatten()
    }

    /// The last device list of `user_id`, if this profile kept one.
    pub fn device_list(&self, user_id: &str) -> Option<DeviceList> {
        self.cached_list()
            .filter(|cache| !user_id.is_empty() && cache.user_id == user_id)
            .map(|cache| cache.list)
    }

    /// The cached devices of `user_id` (this one included); empty for another
    /// or no account, or when the server has not confirmed them for a week.
    pub fn own_devices(&self, user_id: &str) -> Vec<OwnDevice> {
        if user_id.is_empty() {
            return Vec::new();
        }
        self.cached_list()
            .filter(|cache| {
                cache.user_id == user_id && now() - cache.confirmed_at < OWN_CACHE_TTL_S
            })
            .map(|cache| {
                std::iter::once(&cache.list.current_device)
                    .chain(&cache.list.devices)
                    .filter_map(|d| {
                        Some(OwnDevice {
                            device_id: device_id_of(&d.public_key)?,
                            alias: d.alias.clone(),
                            public_key: d.public_key.clone(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The cached own device with this key.
    pub fn own_device(&self, user_id: &str, public_key: &str) -> Option<OwnDevice> {
        self.own_devices(user_id)
            .into_iter()
            .find(|d| d.public_key == public_key)
    }

    /// The account of the cache, if any (a controller without a live login
    /// still recognises its account's hosts).
    pub fn own_devices_account(&self) -> Option<String> {
        self.cached_list()
            .map(|cache| cache.user_id)
            .filter(|id| !id.is_empty())
    }

    /// Forget the account caches (logout).
    pub fn clear_own_devices(&self) {
        *self
            .0
            .device_list_written
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        let _guard = self.guard();
        for name in [FRIEND_DEVICES, DEVICE_LIST] {
            if let Ok(path) = self.file(name) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::api::DeviceInfo;

    pub(super) fn key(n: u8) -> String {
        farwing_protocol::crypto::b64(&[n; 32])
    }

    pub(super) fn scratch() -> (PathBuf, Store) {
        let dir = std::env::temp_dir().join(format!("farwing-records-{}", uuid::Uuid::new_v4()));
        let path = dir.clone();
        (dir, Store::new(move || Ok(path.clone())))
    }

    #[cfg(feature = "controller")]
    #[test]
    fn direct_history_updates_legacy_records_and_invalidates_cloned_readers() -> Result<()> {
        use crate::transport::direct::Target;

        let (dir, store) = scratch();
        let public = key(1);
        let id = device_id_of(&public).unwrap();
        let old = serde_json::json!({"hosts": [
            {"device_id": id, "public_key": public, "name": "Office", "connect_id": "123456"},
            {"device_id": id, "public_key": key(2), "name": "mismatched"}
        ]});
        crate::storage::write(&dir.join("known_hosts.json"), &old)?;
        let reader = store.clone();
        assert_eq!(reader.known_hosts().len(), 1);
        assert!(!reader.known_host(&id).unwrap().trusted);
        let target = Target::parse("192.0.2.1:3100")?;
        store.remember_host(HostRecord {
            device_id: &id,
            public_key: &public,
            name: "",
            address: Some(&target),
            connect_id: None,
            trusted: true,
        });
        let host = reader.known_host(&id).unwrap();
        assert_eq!(host.address, target.to_string());
        assert_eq!(host.name, "Office");
        assert_eq!(host.connect_id, "123456");
        assert!(host.trusted);

        let other = dir.join("other");
        assert!(
            Store::new(move || Ok(other.clone()))
                .known_hosts()
                .is_empty()
        );
        store.note_host_trust(&id, false);
        assert!(!reader.known_host(&id).unwrap().trusted);
        assert!(store.forget_host(&id)?);
        assert!(reader.known_hosts().is_empty());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn offline_list_is_scoped_to_the_account_and_own_grants_expire() -> Result<()> {
        let (dir, store) = scratch();
        let device = |n| DeviceInfo {
            public_key: key(n),
            status: "online".into(),
            participants_info: vec![Default::default()],
            ..DeviceInfo::default()
        };
        let list = DeviceList {
            current_device: device(1),
            devices: vec![device(2)],
            shared: vec![device(3)],
        };
        store.save_device_list("owner", &list);
        assert!(
            store
                .device_list("owner")
                .unwrap()
                .all()
                .all(|d| d.is_offline() && d.participants_info.is_empty())
        );
        assert!(store.device_list("other").is_none());
        assert!(store.own_devices("other").is_empty());
        assert!(store.own_device("owner", &key(2)).is_some());
        assert!(store.own_device("owner", &key(3)).is_none());

        let path = dir.join("device_list.json");
        let mut cache: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        cache["confirmed_at"] = 0.into();
        crate::storage::write(&path, &cache)?;
        assert!(store.device_list("owner").is_some());
        assert!(store.own_devices("owner").is_empty());
        store.clear_own_devices();
        assert!(!path.exists());
        store.save_device_list("owner", &list);
        assert_eq!(store.own_devices("owner").len(), 2);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
