//! The identity used by a hosting role. Dropping it ends local and guest
//! work, while an account can still belong to another role.
use crate::account::api::{RealtimeTicket, ServerApi};
use crate::account::client::AccountClient;
use crate::account::registration::runtime::Handle as Device;
use crate::account::server::ServerConfig;
use crate::features::host::access::runtime::Handle;
use crate::i18n::t;
use crate::transport::direct::LocalDevice;
use anyhow::{Result, bail};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub struct Identity<C, W> {
    source: Source<C>,
    access: Handle<W>,
}

enum Source<C> {
    Account(Arc<C>),
    Guest(Guest),
    /// No server at all: direct connections only
    /// (`docs/protocol/v2-design.md` §12.7).
    Local(Local),
}
struct Local {
    device: LocalDevice,
    generation: String,
    ended: CancellationToken,
}
struct Guest {
    device: Device,
    server: fn() -> Result<ServerConfig>,
    generation: String,
    api: tokio::sync::Mutex<Option<ServerApi>>,
    ended: CancellationToken,
}

impl<C, W> Drop for Identity<C, W> {
    fn drop(&mut self) {
        match &self.source {
            Source::Guest(guest) => guest.ended.cancel(),
            Source::Local(local) => local.ended.cancel(),
            Source::Account(_) => {}
        }
    }
}

impl<C, W: Clone + Default> Identity<C, W> {
    pub fn local(device: LocalDevice, access: &Handle<W>) -> Self {
        Self {
            source: Source::Local(Local {
                generation: format!("guest:{}", device.identity.client_id),
                device,
                ended: CancellationToken::new(),
            }),
            access: access.clone(),
        }
    }

    pub fn guest(
        device: Device,
        installation: &str,
        server: fn() -> Result<ServerConfig>,
        access: &Handle<W>,
    ) -> Self {
        Self {
            source: Source::Guest(Guest {
                generation: format!("guest:{installation}"),
                device,
                server,
                api: tokio::sync::Mutex::new(None),
                ended: CancellationToken::new(),
            }),
            access: access.clone(),
        }
    }

    pub fn is_guest(&self) -> bool {
        matches!(self.source, Source::Guest(_))
    }
    pub fn is_local(&self) -> bool {
        matches!(self.source, Source::Local(_))
    }

    pub fn direct_device(&self, load: impl FnOnce() -> Result<LocalDevice>) -> Result<LocalDevice> {
        match &self.source {
            Source::Local(local) => Ok(local.device.clone()),
            _ => load(),
        }
    }

    pub async fn close(&self, close_account: impl AsyncFnOnce(&C)) {
        self.access.retire();
        match &self.source {
            Source::Account(account) => close_account(account).await,
            Source::Guest(guest) => {
                guest.ended.cancel();
                guest.api.lock().await.take();
            }
            Source::Local(local) => local.ended.cancel(),
        }
    }
}

impl<C: AccountClient, W: Clone + Default> Identity<C, W> {
    pub fn signed_in(account: Arc<C>, access: &Handle<W>) -> Self {
        Self {
            source: Source::Account(account),
            access: access.clone(),
        }
    }

    /// The account client, when hosting signed in.
    pub fn account(&self) -> Option<Arc<C>> {
        match &self.source {
            Source::Account(c) => Some(Arc::clone(c)),
            _ => None,
        }
    }
    /// The logged-in account, if any.
    pub fn account_user_id(&self) -> Option<String> {
        match &self.source {
            Source::Account(c) => Some(c.account().user_id().to_owned()),
            _ => None,
        }
    }

    pub fn generation(&self) -> String {
        match &self.source {
            Source::Account(c) => c.account().account_generation(),
            Source::Guest(c) => c.generation.clone(),
            Source::Local(c) => c.generation.clone(),
        }
    }
    pub fn matches_saved(&self, saved: &str) -> bool {
        if matches!(self.source, Source::Local(_)) {
            return true;
        }
        if self.is_guest() {
            saved.is_empty()
        } else {
            self.generation() == saved
        }
    }
    pub fn device_id(&self) -> String {
        match &self.source {
            Source::Account(c) => c.account().device_id(),
            Source::Guest(c) => {
                c.device
                    .identity()
                    .client_identity()
                    .expect("validated device")
                    .device_id
            }
            Source::Local(c) => c.device.identity.device_id.clone(),
        }
    }
    pub fn presence_key(&self) -> String {
        match &self.source {
            Source::Account(c) => c.account().presence_key(),
            Source::Guest(c) => {
                c.device
                    .identity()
                    .client_identity()
                    .expect("validated installation")
                    .client_id
            }
            Source::Local(c) => c.device.identity.client_id.clone(),
        }
    }
    pub fn ended(&self) -> CancellationToken {
        match &self.source {
            Source::Account(c) => c.account().ended(),
            Source::Guest(c) => c.ended.clone(),
            Source::Local(c) => c.ended.clone(),
        }
    }
    pub fn is_active(&self) -> bool {
        !self.ended().is_cancelled()
    }
    pub fn retire(&self) {
        self.access.retire();
        match &self.source {
            Source::Account(c) => c.account().retire(),
            Source::Guest(c) => c.ended.cancel(),
            Source::Local(c) => c.ended.cancel(),
        }
    }

    async fn request<T, F>(&self, request: impl FnOnce(ServerApi) -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        match &self.source {
            Source::Account(account) => account.account().request_waiting(request).await,
            Source::Guest(guest) => guest.request(&self.access, request).await,
            Source::Local(_) => bail!("{}", t().session.error_direct_only_no_server),
        }
    }

    pub async fn wol_info(&self, info: farwing_protocol::api::WolInfoRequest) -> Result<bool> {
        if self.is_guest() {
            bail!("{}", t().session.error_guest_no_wol);
        }
        self.request(|api| async move { api.wol_info(info).await })
            .await
    }
    pub async fn wol_enabled(&self) -> Result<bool> {
        anyhow::ensure!(!self.is_guest(), "{}", t().common.signed_out);
        let devices = self
            .request(|api| async move { api.list_devices().await })
            .await?;
        anyhow::ensure!(
            devices.current_device.device_id == self.device_id(),
            "{}",
            t().session.error_local_identity_changed
        );
        Ok(devices.current_device.support_wol)
    }
    pub async fn power_response(
        &self,
        request_id: String,
        code: i32,
        message: String,
    ) -> Result<()> {
        if self.is_guest() {
            bail!("{}", t().session.error_guest_no_power);
        }
        self.request(|api| async move { api.host_power_response(&request_id, code, message).await })
            .await
    }
    /// The server's multi-viewer forwarding, if it forwards.
    pub async fn forwarding(&self) -> Result<Option<farwing_protocol::api::Forwarding>> {
        self.request(|api| async move { api.server_info().await })
            .await
            .map(|info| info.features.forwarding)
    }
    pub async fn sfu_create_room(
        &self,
        sessions: Vec<String>,
        mode: farwing_protocol::api::ForwardMode,
        offer: String,
    ) -> Result<farwing_protocol::api::RoomCreated> {
        self.request(|api| async move { api.sfu_create_room(sessions, mode, offer).await })
            .await
    }
    pub async fn sfu_update_room(&self, room: String, sessions: Vec<String>) -> Result<()> {
        self.request(|api| async move { api.sfu_update_room(&room, Some(sessions), None).await })
            .await
            .map(|_| ())
    }
    pub async fn sfu_close_room(&self, room: String) -> Result<()> {
        self.request(|api| async move { api.sfu_close_room(&room).await })
            .await
    }
    /// A single-use ticket for this device's presence connection.
    pub async fn presence_ticket(&self) -> Result<RealtimeTicket> {
        self.request(|api| async move { api.presence_ticket().await })
            .await
    }
    /// This installation's identity (device key) for signing session SDPs.
    pub fn client_identity(&self) -> Result<crate::account::api::ClientIdentity> {
        match &self.source {
            Source::Account(c) => c.account().client_identity(),
            Source::Guest(c) => c.device.identity().client_identity(),
            Source::Local(c) => Ok(c.device.identity.clone()),
        }
    }
    /// The device policy this installation last published.
    pub fn published_policy(&self) -> crate::account::api::DevicePolicy {
        match &self.source {
            Source::Account(c) => c.account().published_policy(),
            Source::Guest(c) => c.device.identity().policy(),
            Source::Local(_) => self.access.device_policy(),
        }
    }
    /// The policy the local settings call for.
    pub fn desired_policy(&self) -> crate::account::api::DevicePolicy {
        crate::account::api::DevicePolicy {
            wol: self.published_policy().wol,
            ..self.access.device_policy()
        }
    }
    /// Publish what the owner allows on this device.
    pub async fn publish(&self, policy: crate::account::api::DevicePolicy) -> Result<()> {
        match &self.source {
            Source::Account(c) => c.account().set_policy(policy).await,
            Source::Guest(c) => {
                self.request(|api| async move { api.set_policy(&policy).await })
                    .await?;
                c.device.set_policy(policy).await
            }
            // Nothing to publish without a server.
            Source::Local(_) => Ok(()),
        }
    }
    /// Remote boot of this device (`policy.wol`).
    pub async fn set_wol_enabled(&self, enabled: bool) -> Result<()> {
        anyhow::ensure!(!self.is_guest(), "{}", t().common.signed_out);
        self.publish(crate::account::api::DevicePolicy {
            wol: enabled,
            ..self.desired_policy()
        })
        .await
    }
    pub async fn host_assist_identity(&self) -> Result<String> {
        let value = self
            .request(|api| async move { api.host_assist_identity().await })
            .await?;
        crate::account::assist::normalize_connect_id(&value)
    }
    pub async fn host_assist_pake(
        &self,
        id: &str,
        reply: farwing_protocol::api::AssistPakeReply,
    ) -> Result<()> {
        self.request(|api| async move { api.host_assist_pake(id, &reply).await })
            .await
    }
    pub async fn host_assist_decision(
        &self,
        id: &str,
        decision: farwing_protocol::api::AssistDecision,
    ) -> Result<()> {
        self.request(|api| async move { api.host_assist_decision(id, &decision).await })
            .await
    }
}

impl Guest {
    async fn request<T, F, W: Clone + Default>(
        &self,
        access: &Handle<W>,
        request: impl FnOnce(ServerApi) -> F,
    ) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        let operation = async {
            let mut active = self.api.lock().await;
            if active.is_none() {
                // A guest host has a registered device but no account; its
                // guest session lives in memory only.
                let identity = self.device.ensure(false).await?;
                let mut api =
                    ServerApi::for_identity(&(self.server)()?, identity.client_identity()?)?;
                let session = api.create_guest().await?;
                api.authenticate_guest(session)?;
                *active = Some(api);
            }
            let api = active.as_ref().unwrap().clone();
            drop(active);
            let response = request(api).await;
            if response
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<crate::account::api::ApiFailure>())
                .is_some_and(|failure| failure.retires_account() || failure.invalid_device())
            {
                access.retire();
                self.ended.cancel();
            }
            response
        };
        tokio::select! {
            biased;
            _ = self.ended.cancelled() => bail!("{}", t().session.error_guest_host_ended),
            result = operation => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::{
        api::{ApiFailure, ErrorCode},
        auth::NativeIdentity,
        registration::{Reply, Request, runtime},
    };
    use crate::features::host::{access::runtime::Hooks, assist};
    use crate::transport::direct::store::Store;
    use std::cell::RefCell;

    fn access() -> Handle<()> {
        let records = Store::new(|| bail!("no profile directory"));
        Handle::new(
            "test".into(),
            true,
            assist::Handle::new(records, || Some(false)),
            Hooks {
                managed: || false,
                has_trusted: || false,
                set_forwarding_mode: |_| {},
            },
        )
    }

    #[derive(Clone)]
    struct Offline;

    impl runtime::Backend for Offline {
        fn server(&self) -> Result<ServerConfig> {
            bail!("no registration expected")
        }
        async fn register(&self, _: Request) -> Result<Reply> {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn a_revoked_guest_releases_host_access_and_cannot_reuse_the_cached_api() -> Result<()> {
        let profile = NativeIdentity::generate()?;
        let device = profile.client_identity()?;
        let runtime = runtime::Runtime::start(RefCell::new(profile), Offline)?;
        let host = access();
        host.set_allowed(true);
        let lease = host.lease(&host.subscribe().borrow().unwrap());
        let identity = Identity::<(), _>::guest(
            runtime.handle(),
            &device.client_id,
            || bail!("no new guest expected"),
            &host,
        );
        let Source::Guest(guest) = &identity.source else {
            unreachable!()
        };
        let server = ServerConfig::new("https://example.test", Some(&"ab".repeat(32)), None)?;
        let mut api = ServerApi::for_identity(&server, device)?;
        api.authenticate_guest(farwing_protocol::api::GuestSession {
            guest_token: format!(
                "{}{}",
                farwing_protocol::ids::GUEST_TOKEN_PREFIX,
                "a".repeat(43)
            ),
            expires_at: chrono::Utc::now().timestamp() + 60,
        })?;
        guest.api.lock().await.replace(api);
        let failure =
            |code| async move { Err::<(), anyhow::Error>(ApiFailure::new(code, "test").into()) };
        let error = guest
            .request(&host, |_| failure(ErrorCode::Network))
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<ApiFailure>().unwrap().code,
            ErrorCode::Network
        );
        assert!(lease.requested() && !guest.ended.is_cancelled());
        let error = guest
            .request(&host, |_| failure(ErrorCode::DeviceUnauthorized))
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<ApiFailure>().unwrap().code,
            ErrorCode::DeviceUnauthorized
        );
        assert!(!lease.requested() && guest.ended.is_cancelled());
        assert!(
            guest
                .request::<(), _, _>(&host, |_| async { unreachable!() })
                .await
                .is_err()
        );
        identity.close(async |_| unreachable!()).await;
        assert!(guest.api.lock().await.is_none());
        runtime.close().await;
        Ok(())
    }

    #[test]
    fn a_direct_host_keeps_the_bound_device_until_its_owner_drops() -> Result<()> {
        let local = LocalDevice::from_identity(
            NativeIdentity::generate()?.client_identity()?,
            "device".into(),
        )?;
        let expected = local.identity.device_id.clone();
        let identity = Identity::<(), _>::local(local, &access());
        let Source::Local(local) = &identity.source else {
            unreachable!()
        };
        let ended = local.ended.clone();
        assert!(!identity.is_guest() && identity.is_local());
        assert_eq!(
            identity
                .direct_device(|| unreachable!())?
                .identity
                .device_id,
            expected
        );
        drop(identity);
        assert!(ended.is_cancelled());
        Ok(())
    }
}
