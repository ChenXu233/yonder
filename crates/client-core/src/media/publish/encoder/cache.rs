//! Reuse verified capabilities until the source or local graphics stack changes.
use super::super::format;
use crate::i18n::t;
use crate::media::{capture, selection::EncodingAdapter};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Capabilities {
    pub screen: capture::Screen,
    pub codecs: Vec<format::Capability>,
    pub adapters: Vec<EncodingAdapter>,
}

/// Inventory and real sample acquisition for a single host profile.
pub trait Provider: Clone + Send + Sync + 'static {
    fn build(&self) -> &'static str;
    fn cache_path(&self) -> Option<PathBuf>;
    fn adapters(&self) -> Result<Vec<EncodingAdapter>>;
    fn probe(
        &self,
        screen: &capture::Screen,
        gpu_compatibility: bool,
        active: &dyn Fn() -> bool,
    ) -> Result<Vec<format::Capability>>;
}

#[derive(Default)]
pub struct Cache<B> {
    backend: B,
    cached: tokio::sync::Mutex<Option<Arc<Capabilities>>>,
}

fn same_probe_source(a: &capture::Screen, b: &capture::Screen) -> bool {
    // The check encodes a 720p/30fps sample on each graphics adapter; its
    // limits are the encoders' own. Which screen gives the sample (its name,
    // size, placement) does not change it, only the adapters behind it and
    // HDR: a virtual screen, made anew under a new name each time, reuses
    // the result of the screen it replaced (15 s of encoder openings).
    a.adapter == b.adapter
        && a.render_adapter.unwrap_or(a.adapter) == b.render_adapter.unwrap_or(b.adapter)
        && a.hdr == b.hdr
}
impl<B: Provider> Cache<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            cached: Default::default(),
        }
    }
    pub fn snapshot(&self) -> Option<Arc<Capabilities>> {
        self.cached.try_lock().ok()?.clone()
    }
    pub async fn prepare(
        &self,
        screen: capture::Screen,
        gpu_compatibility: bool,
        active: impl Fn() -> bool + Send + 'static,
    ) -> Result<Arc<Capabilities>> {
        let mut cached = self.cached.lock().await;
        ensure!(active(), "{}", t().features.host_media_cancelled);
        let backend = self.backend.clone();
        let adapters = tokio::task::spawn_blocking(move || backend.adapters()).await??;
        ensure!(active(), "{}", t().features.host_media_cancelled);
        if let Some(capabilities) = cached.as_ref()
            && same_probe_source(&capabilities.screen, &screen)
            && capabilities.adapters == adapters
        {
            let capabilities = Arc::new(Capabilities {
                screen,
                codecs: capabilities.codecs.clone(),
                adapters,
            });
            *cached = Some(capabilities.clone());
            tracing::info!("host media capabilities reused");
            return Ok(capabilities);
        }
        // The probe takes seconds (every encoder is opened once). Its result
        // only depends on the graphics stack and the source, so it is kept on
        // disk across restarts and recomputed when any of them changes.
        let key = ProbeKey::new(self.backend.build(), &screen, &adapters, gpu_compatibility);
        let luids = disk::Luids {
            listed: adapters.iter().map(|adapter| adapter.luid).collect(),
            source: screen.adapter,
        };
        let stored = {
            let (key, luids, backend) = (key.clone(), luids.clone(), self.backend.clone());
            tokio::task::spawn_blocking(move || disk::load(&backend.cache_path()?, &key, &luids))
                .await
                .ok()
                .flatten()
        };
        if let Some(codecs) = stored {
            tracing::info!(
                capabilities = codecs.len(),
                "host media capabilities restored from disk"
            );
            let capabilities = Arc::new(Capabilities {
                screen,
                codecs,
                adapters,
            });
            *cached = Some(capabilities.clone());
            return Ok(capabilities);
        }
        let backend = self.backend.clone();
        let capabilities = tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            ensure!(active(), "{}", t().features.host_media_cancelled);
            let codecs = backend.probe(&screen, gpu_compatibility, &active)?;
            ensure!(active(), "{}", t().features.host_media_cancelled);
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis(),
                screen_id = screen.id,
                capabilities = codecs.len(),
                "host media capabilities prepared"
            );
            Ok::<_, anyhow::Error>(Arc::new(Capabilities {
                screen,
                codecs,
                adapters,
            }))
        })
        .await
        .context(t().features.host_probe_interrupted)??;
        let codecs = capabilities.codecs.clone();
        let backend = self.backend.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(path) = backend.cache_path() {
                disk::store(&path, key, codecs, &luids);
            }
        });
        *cached = Some(capabilities.clone());
        Ok(capabilities)
    }
    pub async fn replace(&self, value: Option<Capabilities>) {
        *self.cached.lock().await = value.map(Arc::new);
    }
    pub async fn invalidate(&self) {
        self.cached.lock().await.take();
    }
}

/// What an encoder probe result depends on. Adapter LUIDs change across
/// reboots, so adapters are identified by PCI identity, name and driver.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct ProbeKey {
    build: String,
    gpu_compatibility: bool,
    adapters: Vec<(Option<crate::media::selection::GpuId>, u32, String, u64)>,
    source_adapter: Option<usize>,
    render_adapter: Option<usize>,
    hdr: bool,
}

impl ProbeKey {
    fn new(
        build: &str,
        screen: &capture::Screen,
        adapters: &[EncodingAdapter],
        gpu_compatibility: bool,
    ) -> Self {
        let index = |luid: u64| adapters.iter().position(|a| a.luid == luid);
        Self {
            build: build.to_owned(),
            gpu_compatibility,
            adapters: adapters
                .iter()
                .map(|a| (a.id, a.vendor, a.name.clone(), a.driver))
                .collect(),
            source_adapter: index(screen.adapter),
            render_adapter: index(screen.render_adapter.unwrap_or(screen.adapter)),
            hdr: screen.hdr,
        }
    }
}

/// Encoder probe results kept per profile (`cache/encoder-probe.json`).
mod disk {
    use super::{ProbeKey, format};
    use serde::{Deserialize, Serialize};
    use std::path::Path;

    const ENTRIES: usize = 8;
    const MAX_AGE_SECONDS: i64 = 30 * 24 * 3600;

    #[derive(Default, Serialize, Deserialize)]
    struct Store {
        #[serde(default)]
        entries: Vec<Entry>,
    }

    #[derive(Serialize, Deserialize)]
    struct Entry {
        key: ProbeKey,
        codecs: Vec<(Adapter, format::Capability)>,
        saved_at: i64,
    }

    /// A codec's adapter by its place in the key: the LUID in the codec is
    /// only valid until the next reboot.
    #[derive(Clone, Copy, Serialize, Deserialize)]
    enum Adapter {
        Listed(usize),
        Source,
    }

    /// The current LUIDs of the key's adapters and source.
    #[derive(Clone)]
    pub(super) struct Luids {
        pub listed: Vec<u64>,
        pub source: u64,
    }

    fn read(path: &Path) -> Store {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub(super) fn load(
        path: &Path,
        key: &ProbeKey,
        luids: &Luids,
    ) -> Option<Vec<format::Capability>> {
        let now = chrono::Utc::now().timestamp();
        read(path)
            .entries
            .into_iter()
            .find(|entry| entry.key == *key && now - entry.saved_at < MAX_AGE_SECONDS)?
            .codecs
            .into_iter()
            .map(|(adapter, mut codec)| {
                codec.adapter = match adapter {
                    Adapter::Listed(index) => *luids.listed.get(index)?,
                    Adapter::Source => luids.source,
                };
                Some(codec)
            })
            .collect::<Option<Vec<_>>>()
            .filter(|codecs| !codecs.is_empty())
    }

    pub(super) fn store(
        path: &Path,
        key: ProbeKey,
        codecs: Vec<format::Capability>,
        luids: &Luids,
    ) {
        if codecs.is_empty() {
            return;
        }
        let Some(codecs) = codecs
            .into_iter()
            .map(|codec| {
                let adapter = match luids.listed.iter().position(|&luid| luid == codec.adapter) {
                    Some(index) => Adapter::Listed(index),
                    None if codec.adapter == luids.source => Adapter::Source,
                    None => return None,
                };
                Some((adapter, codec))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let mut store = read(path);
        store.entries.retain(|entry| entry.key != key);
        store.entries.insert(
            0,
            Entry {
                key,
                codecs,
                saved_at: chrono::Utc::now().timestamp(),
            },
        );
        store.entries.truncate(ENTRIES);
        if let Err(error) = crate::storage::write(path, &store) {
            tracing::debug!(%error, "encoder probe cache not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{capture, same_probe_source};

    fn screen(
        device_name: &str,
        width: u32,
        adapter: u64,
        render_adapter: Option<u64>,
    ) -> capture::Screen {
        capture::Screen {
            id: 0,
            device_name: device_name.into(),
            display_name: String::new(),
            width,
            height: width * 9 / 16,
            left: 0,
            top: 0,
            primary: true,
            fps: 60,
            dpi_scale: Some(100),
            hdr: false,
            adapter,
            render_adapter,
            identity: Some(device_name.to_ascii_lowercase()),
        }
    }

    #[test]
    fn a_new_virtual_screen_on_the_same_adapter_keeps_the_check() {
        let panel = screen(r"\.\DISPLAY5", 2560, 7, None);
        assert!(same_probe_source(
            &panel,
            &screen(r"\.\DISPLAY46", 1920, 7, Some(7))
        ));
        assert!(!same_probe_source(
            &panel,
            &screen(r"\.\DISPLAY46", 1920, 7, Some(9))
        ));
        assert!(!same_probe_source(
            &panel,
            &screen(r"\.\DISPLAY5", 2560, 9, None)
        ));
        let mut hdr = panel.clone();
        hdr.hdr = true;
        assert!(!same_probe_source(&panel, &hdr));
    }

    #[test]
    fn disk_cache_remaps_adapter_ids_and_checks_driver_and_compatibility() {
        use super::{
            EncodingAdapter, ProbeKey, disk,
            format::{Backend, Capability, Format},
        };
        let path =
            std::env::temp_dir().join(format!("farwing-probe-{}.json", uuid::Uuid::new_v4()));
        let adapter = |luid, driver| EncodingAdapter {
            id: None,
            luid,
            vendor: 0x10de,
            name: "GPU".into(),
            driver,
        };
        let original = screen("screen", 1920, 7, Some(8));
        let key = ProbeKey::new("test", &original, &[adapter(8, 1)], false);
        let capabilities =
            [(8, Backend::Nvidia), (7, Backend::Software)].map(|(adapter, backend)| Capability {
                adapter,
                backend,
                format: Format::AVC,
                maximum: (1920, 1080),
            });
        disk::store(
            &path,
            key,
            capabilities.into(),
            &disk::Luids {
                listed: vec![8],
                source: 7,
            },
        );

        let next = screen("replacement", 1280, 10, Some(20));
        let current = disk::Luids {
            listed: vec![20],
            source: 10,
        };
        let lookup = |driver, compatible| {
            let key = ProbeKey::new("test", &next, &[adapter(20, driver)], compatible);
            disk::load(&path, &key, &current)
        };
        let codecs = lookup(1, false).unwrap();
        assert_eq!((codecs[0].adapter, codecs[1].adapter), (20, 10));
        assert!(lookup(2, false).is_none());
        assert!(lookup(1, true).is_none());
        crate::storage::remove(&path).unwrap();
    }
}
