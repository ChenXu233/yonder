//! Settings and NAT discovery shared by the sessions of one application profile.
use super::direct::store;
use crate::account::{api::ServerApi, server::ServerConfig};
use crate::i18n::t;
use anyhow::{Context, Result};
use farwing_net::nat::{Config, Discovery, Monitor, Network};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Predict a symmetric peer's ports (and let it predict ours).
    pub aggressive_punching: bool,
    /// Request PCP / NAT-PMP / UPnP-IGD mappings for the ICE UDP port.
    pub port_mapping: bool,
    /// Accept direct connections on [`Settings::direct_port`] (§12.1).
    pub direct: bool,
    /// TCP port of the direct endpoint; direct sessions use the UDP ports
    /// from the same number.
    pub direct_port: u16,
    /// Announce this host on the LAN and answer discovery queries (§12.4).
    pub lan_discovery: bool,
    /// Host without the server: direct connections only (§12.7).
    pub serverless: bool,
    /// Media through the server's forwarder only end-to-end encrypted, as
    /// host and as viewer (`docs/protocol/camera-design.md` §8.2).
    pub e2ee_only: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            aggressive_punching: true,
            port_mapping: true,
            direct: true,
            direct_port: farwing_protocol::direct::DEFAULT_PORT,
            lan_discovery: true,
            serverless: false,
            e2ee_only: false,
        }
    }
}

/// Lowest and highest direct endpoint port the settings accept.
pub const DIRECT_PORTS: std::ops::RangeInclusive<u16> = 1024..=65_000;

impl Settings {
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            DIRECT_PORTS.contains(&self.direct_port),
            "{}",
            (t().session.direct_port_range)(*DIRECT_PORTS.start(), *DIRECT_PORTS.end())
        );
        Ok(())
    }
}

/// Each profile has its own network settings, direct records and discovery cache.
/// Resolve the application directory lazily so a missing profile can still use defaults.
pub struct NetworkProfile {
    data_dir: Box<dyn Fn() -> Result<PathBuf> + Send + Sync>,
    settings: OnceLock<watch::Sender<Settings>>,
    pub records: store::Store,
    pub discovery: Arc<Discovery>,
}

impl NetworkProfile {
    pub fn new(
        data_dir: impl Fn() -> Result<PathBuf> + Clone + Send + Sync + 'static,
        route: fn() -> Option<Network>,
    ) -> Self {
        Self {
            records: store::Store::new(data_dir.clone()),
            data_dir: Box::new(data_dir),
            settings: OnceLock::new(),
            discovery: Arc::new(Discovery::new(route)),
        }
    }

    pub fn data_dir(&self) -> Result<PathBuf> {
        (self.data_dir)()
    }

    fn path(&self) -> Result<PathBuf> {
        Ok(self.data_dir()?.join("network.json"))
    }

    fn read(&self) -> Settings {
        self.path()
            .and_then(|path| crate::storage::read(&path).context(t().session.network_settings_read_failed))
            .unwrap_or_else(|error| {
                tracing::warn!(error = %format!("{error:#}"), "network settings unavailable; using defaults");
                None
            })
            .unwrap_or_default()
    }

    fn values(&self) -> &watch::Sender<Settings> {
        self.settings.get_or_init(|| watch::channel(self.read()).0)
    }

    fn publish(&self, settings: Settings) {
        let values = self.settings.get_or_init(|| watch::channel(settings).0);
        values.send_if_modified(|current| {
            let changed = *current != settings;
            *current = settings;
            changed
        });
    }

    /// Reload before opening a connection, including changes made by another process.
    pub fn load(&self) -> Settings {
        let settings = self.read();
        self.publish(settings);
        settings
    }

    /// The last value loaded or saved, for frequent reads by the UI and sessions.
    pub fn current(&self) -> Settings {
        *self.values().borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<Settings> {
        self.values().subscribe()
    }

    pub fn save(&self, settings: Settings) -> Result<()> {
        settings.validate()?;
        crate::storage::write(&self.path()?, &settings)
            .context(t().session.network_settings_save_failed)?;
        self.publish(settings);
        Ok(())
    }

    pub fn config(&self) -> Config {
        let settings = self.load();
        Config {
            aggressive_punching: settings.aggressive_punching,
            port_mapping: settings.port_mapping,
            discovery: Arc::clone(&self.discovery),
        }
    }
}

/// The application holds the route watcher for the lifetime of this task.
/// The net monitor skips endpoint lookup for a route with a fresh cached result.
pub async fn run_monitor(
    mut monitor: Monitor<'_>,
    changes: &Notify,
    server: impl Fn() -> Result<ServerConfig>,
) {
    loop {
        monitor
            .refresh(async {
                let info = ServerApi::new(&server()?)?
                    .server_info()
                    .await
                    .context("server information")?;
                Ok(info.features.nat_discovery)
            })
            .await;
        tokio::select! {
            _ = changes.notified() => {
                // Coalesce bursts of interface, address and route notifications.
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            _ = monitor.wait() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_files() {
        assert_eq!(
            serde_json::from_str::<Settings>("{}").unwrap(),
            Settings::default()
        );
        let partial: Settings = serde_json::from_str(r#"{"port_mapping":false}"#).unwrap();
        assert!(partial.aggressive_punching && !partial.port_mapping);
        assert!(partial.direct && partial.lan_discovery && !partial.serverless);
        assert_eq!(partial.direct_port, farwing_protocol::direct::DEFAULT_PORT);
    }

    #[test]
    fn direct_port_is_validated() {
        assert!(Settings::default().validate().is_ok());
        for port in [0, 80, 1023, 65_001, u16::MAX] {
            let settings = Settings {
                direct_port: port,
                ..Default::default()
            };
            assert!(settings.validate().is_err(), "{port}");
        }
    }

    #[test]
    fn settings_reload_and_notify_only_for_committed_changes() -> Result<()> {
        let root = std::env::temp_dir().join(format!("farwing-network-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root)?;
        let path = root.join("network.json");
        std::fs::write(&path, br#"{"direct_port":12345,"port_mapping":false}"#)?;
        let profile = NetworkProfile::new(
            {
                let root = root.clone();
                move || Ok(root.clone())
            },
            || None,
        );
        let mut changes = profile.subscribe();
        let initial = *changes.borrow_and_update();
        assert_eq!(initial.direct_port, 12345);
        assert!(!initial.port_mapping);
        assert!(initial.aggressive_punching);
        let updated = Settings {
            e2ee_only: true,
            serverless: true,
            ..initial
        };
        profile.save(updated)?;
        assert!(changes.has_changed()?);
        assert_eq!(*changes.borrow_and_update(), updated);
        assert_eq!(crate::storage::read::<Settings>(&path)?, Some(updated));
        profile.save(updated)?;
        assert!(
            profile
                .save(Settings {
                    direct_port: 80,
                    ..initial
                })
                .is_err()
        );
        assert!(!changes.has_changed()?);
        assert_eq!(profile.load(), updated);
        assert!(!changes.has_changed()?);

        // The resident process can update this file between sessions.
        std::fs::write(&path, br#"{"aggressive_punching":false}"#)?;
        assert_eq!(profile.current(), updated);
        let config = profile.config();
        assert!(!config.aggressive_punching && config.port_mapping);
        assert!(Arc::ptr_eq(&config.discovery, &profile.discovery));
        assert!(changes.has_changed()?);
        assert_eq!(*changes.borrow_and_update(), profile.current());
        std::fs::write(&path, b"{")?;
        assert_eq!(profile.load(), Settings::default());
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
