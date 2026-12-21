//! The account owner publishes changed device facts and wallpaper. An old
//! owner must stop after a login change, even if its API object still works.
use super::{LoginSession, NativeIdentity, ServerApi};
use crate::account::DeviceProfile;
use crate::account::api::{ClientIdentity, DeviceDetail};
use crate::account::registration::runtime::Handle;
use crate::i18n::t;
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// Sampling and credential reads run on blocking workers.
pub trait Backend: Clone + Send + Sync + 'static {
    /// Metadata or another cheap identifier of the current wallpaper.
    type Source: Clone + PartialEq + Send + 'static;

    /// Read existing credentials only. Losing the owner ends publication.
    fn saved_owner(&self) -> Result<(NativeIdentity, LoginSession)>;
    fn data_dir(&self) -> Result<PathBuf>;
    fn profile(&self) -> Result<DeviceProfile>;
    fn reported_profile(&self) -> Option<DeviceProfile>;
    fn wallpaper_source(&self) -> Result<Self::Source>;
    fn wallpaper_image(&self, source: &Self::Source) -> Result<Vec<u8>>;
    /// Wait for an explicit refresh. The regular timer runs in the publisher.
    fn refresh(&self) -> impl Future<Output = ()> + Send;
    fn report(&self, report: Report);
}

pub enum Report {
    Registration(String),
    Readback(String, Option<DeviceDetail>),
    Wallpaper(String, Option<String>),
}

#[derive(Default)]
pub struct Publisher {
    identity: Option<String>,
    task: Option<JoinHandle<()>>,
}

impl Drop for Publisher {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Publisher {
    /// A profile starts one job per identity after the account is validated.
    pub fn schedule(
        &mut self,
        device: &Handle,
        session: &LoginSession,
        api: ServerApi,
        ended: CancellationToken,
        backend: impl Backend,
    ) {
        let Ok(identity) = device.identity().client_identity() else {
            return;
        };
        if !identity.registered() || ended.is_cancelled() {
            return;
        }
        let key = receipt_key(session, &identity);
        if self.identity.as_ref() == Some(&key) {
            return;
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.identity = Some(key.clone());
        let job = Job {
            device: device.clone(),
            session: session.clone(),
            identity,
            api,
            key,
            backend,
        };
        self.task = Some(tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = ended.cancelled() => {},
                result = job.run() => if let Err(error) = result {
                    job.backend.report(Report::Wallpaper(
                        (t().session.report_stopped)(&format!("{error:#}")), None
                    ));
                },
            }
        }));
    }

    /// Take the task under the profile lock, then abort and join outside the lock.
    pub fn take_task(&mut self) -> Option<JoinHandle<()>> {
        self.task.take()
    }
}

struct Job<B> {
    device: Handle,
    session: LoginSession,
    identity: ClientIdentity,
    api: ServerApi,
    key: String,
    backend: B,
}

struct Wallpaper<S> {
    source: Option<S>,
    source_error: Option<String>,
    image: Option<Bytes>,
    due: Instant,
    failures: u32,
}

impl<B: Backend> Job<B> {
    async fn run(&self) -> Result<()> {
        let mut wallpaper = Wallpaper {
            source: None,
            source_error: None,
            image: None,
            due: Instant::now(),
            failures: 0,
        };
        let mut explicit = false;
        let mut first = true;
        loop {
            self.verify_owner().await?;
            let changed = self.refresh_profile(explicit).await?;
            if first || changed {
                first = false;
                self.verify_owner().await?;
                let report = match self.api.device_detail(&self.identity.device_id).await {
                    Ok(detail) => {
                        Report::Readback(t().session.report_readback_done.into(), Some(detail))
                    }
                    Err(error) => Report::Readback(
                        (t().session.report_readback_failed)(&format!("{error:#}")),
                        None,
                    ),
                };
                self.backend.report(report);
            }
            self.refresh_wallpaper(&mut wallpaper, explicit).await?;
            explicit = tokio::select! {
                _ = self.backend.refresh() => true,
                _ = tokio::time::sleep(Duration::from_secs(30)) => false,
            };
        }
    }

    async fn verify_owner(&self) -> Result<()> {
        let live = self.device.identity().client_identity()?;
        ensure!(
            same_device(&live, &self.identity),
            "wallpaper identity changed"
        );
        let backend = self.backend.clone();
        let (saved, account) = tokio::task::spawn_blocking(move || backend.saved_owner())
            .await
            .context("wallpaper identity check interrupted")??;
        ensure!(
            same_device(&saved.client_identity()?, &self.identity)
                && account.same_login(&self.session),
            "wallpaper owner changed"
        );
        Ok(())
    }

    async fn refresh_profile(&self, explicit: bool) -> Result<bool> {
        let backend = self.backend.clone();
        match tokio::task::spawn_blocking(move || backend.profile()).await? {
            Ok(current)
                if explicit || self.backend.reported_profile().as_ref() != Some(&current) =>
            {
                if let Err(error) = self.device.ensure(true).await {
                    self.backend
                        .report(Report::Registration((t().session.report_failed)(&format!(
                            "{error:#}"
                        ))));
                }
                Ok(true)
            }
            Err(error) => {
                self.backend
                    .report(Report::Registration((t().session.report_read_failed)(
                        &format!("{error:#}"),
                    )));
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    async fn refresh_wallpaper(
        &self,
        state: &mut Wallpaper<B::Source>,
        explicit: bool,
    ) -> Result<()> {
        let backend = self.backend.clone();
        let source = match tokio::task::spawn_blocking(move || backend.wallpaper_source()).await? {
            Ok(source) => source,
            Err(error) => {
                state.source = None;
                state.image = None;
                let error = format!("{error:#}");
                if state.source_error.as_ref() != Some(&error) {
                    tracing::warn!(%error, "device wallpaper source unavailable");
                    state.source_error = Some(error.clone());
                }
                self.backend.report(Report::Wallpaper(
                    (t().session.wallpaper_unavailable)(&error),
                    None,
                ));
                return Ok(());
            }
        };
        state.source_error = None;
        if explicit || state.source.as_ref() != Some(&source) {
            let backend = self.backend.clone();
            state.source = Some(source.clone());
            match tokio::task::spawn_blocking(move || backend.wallpaper_image(&source)).await? {
                Ok(image) => {
                    state.image = Some(Bytes::from(image));
                    state.due = Instant::now();
                    state.failures = 0;
                }
                Err(error) => {
                    state.image = None;
                    self.backend.report(Report::Wallpaper(
                        (t().session.wallpaper_unconfirmed)(&format!("{error:#}")),
                        None,
                    ));
                    tracing::warn!(error = %format!("{error:#}"), "device wallpaper image not made");
                }
            }
        }
        if let Some(image) = state.image.clone()
            && (explicit || Instant::now() >= state.due)
        {
            self.backend.report(Report::Wallpaper(
                t().session.wallpaper_checking.into(),
                None,
            ));
            match self.synchronize(image).await {
                Ok(()) => {
                    state.failures = 0;
                    state.due = Instant::now() + VERIFY_EVERY;
                }
                Err(error) => {
                    state.failures = state.failures.saturating_add(1);
                    let wait = retry_after(state.failures);
                    state.due = Instant::now() + wait;
                    self.backend.report(Report::Wallpaper(
                        (t().session.wallpaper_unconfirmed)(&format!("{error:#}")),
                        None,
                    ));
                    tracing::warn!(
                        error = %format!("{error:#}"),
                        retry_seconds = wait.as_secs(),
                        "device wallpaper publication not confirmed"
                    );
                }
            }
        }
        Ok(())
    }

    async fn synchronize(&self, image: Bytes) -> Result<()> {
        let current = self.api.list_devices().await?.current_device;
        ensure!(
            current.device_id == self.identity.device_id,
            "{}",
            t().session.report_device_mismatch
        );
        self.verify_owner().await?;
        let image_sha256 = digest(&image);
        let path = self
            .backend
            .data_dir()?
            .join(format!("cache/wallpaper/{}.json", self.key));
        let reader = path.clone();
        let receipt = tokio::task::spawn_blocking(move || {
            crate::storage::read::<Receipt>(&reader).ok().flatten()
        })
        .await
        .context("wallpaper receipt read interrupted")?;
        if receipt.is_some_and(|r| r.matches(&image_sha256, &current.wallpaper_url)) {
            self.backend.report(Report::Wallpaper(
                t().session.wallpaper_synced.into(),
                Some(current.wallpaper_url),
            ));
            return Ok(());
        }
        ensure!(
            farwing_protocol::wallpaper::split(&image).is_some(),
            "{}",
            t().session.wallpaper_format_unsupported
        );
        self.backend.report(Report::Wallpaper(
            t().session.wallpaper_uploading.into(),
            None,
        ));
        self.verify_owner().await?;
        let binding = self.api.upload_wallpaper(image).await;
        self.verify_owner().await?;
        let uploaded_url = binding.as_deref().unwrap_or_default();
        if !uploaded_url.is_empty() {
            // Keep the attempted binding. It is only a hit if the next read
            // returns that URL for this device and this image.
            let record = Receipt::new(image_sha256, uploaded_url);
            tokio::task::spawn_blocking(move || crate::storage::write(&path, &record))
                .await
                .context("wallpaper receipt write interrupted")??;
        }
        let list = self
            .api
            .list_devices()
            .await
            .map_err(|_| anyhow::anyhow!("wallpaper readback failed"))?;
        if list.current_device.device_id == self.identity.device_id
            && !uploaded_url.is_empty()
            && list.current_device.wallpaper_url == uploaded_url
        {
            self.backend.report(Report::Wallpaper(
                t().session.wallpaper_uploaded.into(),
                Some(uploaded_url.to_owned()),
            ));
            return Ok(());
        }
        if let Err(error) = binding {
            return Err(error.context("wallpaper upload failed or unconfirmed"));
        }
        bail!("wallpaper upload accepted but readback differs")
    }
}

fn same_device(current: &ClientIdentity, expected: &ClientIdentity) -> bool {
    current.device_id == expected.device_id
        && current.client_id == expected.client_id
        && current.public_key() == expected.public_key()
}

fn receipt_key(session: &LoginSession, identity: &ClientIdentity) -> String {
    digest(
        serde_json::to_string(&[
            session.user_id(),
            &identity.client_id,
            &identity.public_key(),
            &identity.device_id,
        ])
        .expect("identity strings serialize")
        .as_bytes(),
    )
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    image_sha256: String,
    url_sha256: String,
}

impl Receipt {
    fn new(image_sha256: String, url: &str) -> Self {
        Self {
            image_sha256,
            url_sha256: digest(url.as_bytes()),
        }
    }

    fn matches(&self, image_sha256: &str, url: &str) -> bool {
        !url.is_empty()
            && self.image_sha256 == image_sha256
            && self.url_sha256 == digest(url.as_bytes())
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// How often a published wallpaper is checked against the server (one that
/// lost it, or holds another, gets it again).
const VERIFY_EVERY: Duration = Duration::from_secs(15 * 60);

/// When a failed publication is tried again: 1, 2, 5, 10, then every 30
/// minutes (a server that refused it may have been updated meanwhile).
fn retry_after(failures: u32) -> Duration {
    const MINUTES: [u64; 5] = [1, 2, 5, 10, 30];
    let index = (failures.max(1) as usize - 1).min(MINUTES.len() - 1);
    Duration::from_secs(MINUTES[index] * 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_receipt_requires_both_the_image_and_the_server_url() -> Result<()> {
        let image = digest(b"first");
        let record = Receipt::new(image.clone(), "/wallpaper/a");
        let data = serde_json::to_vec(&record)?;
        let restored: Receipt = serde_json::from_slice(&data)?;
        assert!(restored.matches(&image, "/wallpaper/a"));
        assert!(!restored.matches(&image, ""));
        assert!(!restored.matches(&image, "/wallpaper/b"));
        assert!(!restored.matches(&digest(b"other"), "/wallpaper/a"));
        Ok(())
    }

    #[test]
    fn receipts_survive_relogin_but_never_cross_accounts_or_device_keys() -> Result<()> {
        let device = ClientIdentity::new("client", "abcdefghijklmnop", &[1; 32])?;
        let replaced = ClientIdentity::new("client", "abcdefghijklmnop", &[2; 32])?;
        let session = LoginSession::new("server", "first", "someone", "", "")?;
        let next = LoginSession::new("server", "next", "someone", "", "")?;
        let other = LoginSession::new("server", "other", "other", "", "")?;
        let key = receipt_key(&session, &device);
        assert_eq!(key, receipt_key(&next, &device));
        assert_ne!(key, receipt_key(&other, &device));
        assert_ne!(key, receipt_key(&session, &replaced));
        assert!(!same_device(&device, &replaced));
        Ok(())
    }

    #[test]
    fn a_failed_publication_is_tried_again_later_and_later() {
        let minutes: Vec<u64> = (1..=7)
            .map(|n| super::retry_after(n).as_secs() / 60)
            .collect();
        assert_eq!(minutes, [1, 2, 5, 10, 30, 30, 30]);
    }
}
