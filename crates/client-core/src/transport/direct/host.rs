//! The host's direct endpoint (`docs/protocol/v2-design.md` §12.1–§12.2):
//! TLS listener, handshake and authorisation, then a bridge that presents
//! the session to the host's signalling loop like the server would.

use super::store;
use super::{LocalDevice, ROLE_CONTROLLER, ROLE_HOST, read_frame, refusal, write_frame};
use crate::features::host::assist::{self, Decision};
use crate::session::signal::router::Router;
use crate::transport::nat::{NetworkProfile, Settings};
use anyhow::{Context, Result, bail, ensure};
use farwing_protocol::ErrorCode;
use farwing_protocol::api::{Purpose, Relation};
use farwing_protocol::direct::{
    self as wire, DirectAuthorized, DirectConfirm, DirectHello, DirectPair, DirectPairNonce,
    DirectPaired, DirectPake, method, pake_kind, types as dtypes,
};
use farwing_protocol::error::reason as refusal_reason;
use farwing_protocol::realtime::{
    ControllerInfo, Envelope, PeerIdentity, SessionEnd, SessionIncoming, SessionStart,
    SessionStarted, reason, types,
};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

mod admission;

#[cfg(all(test, feature = "controller"))]
mod tests;

/// The lifetime and permissions of one host. Use the same profile's
/// record store for its assistance handle and direct connections.
pub trait Client: Clone + Send + Sync + 'static {
    fn direct_device(&self) -> Result<LocalDevice>;
    fn is_active(&self) -> bool;
    fn requested(&self) -> bool;
    fn assistance(&self) -> &assist::Handle;
    fn account_user_id(&self) -> Option<String>;
    fn offline(&self) -> bool;
    fn refresh_account_cache(&self) -> impl Future<Output = Result<()>> + Send;
    fn lan_ipv4_addresses() -> Vec<Ipv4Addr>;
}

/// One profile has at most one listening endpoint.
#[derive(Clone, Default)]
pub struct Listener(Arc<AtomicU16>);

/// Longest wait for the controller's `session.start` after authorisation.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest wait for the local user to confirm an assistance request.
const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(65);

struct Endpoint {
    listener: Listener,
    cancel: CancellationToken,
    port: u16,
    _lan: Option<super::lan::Responder>,
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.cancel.cancel();
        let _ =
            self.listener
                .0
                .compare_exchange(self.port, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// Dropping the supervisor closes the listener and its direct sessions.
pub struct Supervisor {
    cancel: CancellationToken,
}
impl Drop for Supervisor {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Listener {
    pub fn port(&self) -> Option<u16> {
        Some(self.0.load(Ordering::Relaxed)).filter(|port| *port != 0)
    }

    /// Use the host session's router for both server and direct participants.
    pub fn start(
        &self,
        client: impl Client,
        router: Arc<Router>,
        network: &NetworkProfile,
    ) -> Supervisor {
        let key = |s: &Settings| (s.direct, s.direct_port, s.lan_discovery);
        let mut changes = network.subscribe();
        let initial = *changes.borrow_and_update();
        let mut applied = key(&initial);
        let listener = self.clone();
        let records = network.records.clone();
        let launch = move |settings: Settings| {
            if !settings.direct {
                router.set_port(None);
                return None;
            }
            match listener.bind(
                client.clone(),
                Arc::clone(&router),
                settings,
                records.clone(),
            ) {
                Ok(endpoint) => Some(endpoint),
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "direct endpoint unavailable");
                    None
                }
            }
        };
        let mut endpoint = launch(initial);
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    changed = changes.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let next = key(&changes.borrow_and_update());
                        if next == applied {
                            continue;
                        }
                        applied = next;
                        drop(endpoint.take());
                        // Let the old listeners close before the port is bound again.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        tracing::info!(
                            direct = next.0,
                            port = next.1,
                            lan = next.2,
                            "direct settings changed; endpoint restarted"
                        );
                        let settings = *changes.borrow();
                        endpoint = launch(settings);
                    }
                }
            }
            drop(endpoint);
        });
        Supervisor { cancel }
    }

    fn bind<C: Client>(
        &self,
        client: C,
        router: Arc<Router>,
        settings: Settings,
        records: store::Store,
    ) -> Result<Endpoint> {
        let local = client.direct_device()?;
        let tls = tokio_rustls::TlsAcceptor::from(super::listener::server_tls()?);
        let (listeners, port) = listen(settings.direct_port)?;
        let shared = Shared::new(client, router, records, local, tls, port);
        let cancel = shared.cancel.clone();
        for listener in listeners {
            let shared = Arc::clone(&shared);
            tokio::spawn(async move { shared.accept(listener).await });
        }
        self.0.store(port, Ordering::Relaxed);
        tracing::info!(port, "direct endpoint listening");
        let lan = settings
            .lan_discovery
            .then(|| {
                super::lan::Responder::start(shared, cancel.child_token(), C::lan_ipv4_addresses)
            })
            .flatten();
        Ok(Endpoint {
            listener: self.clone(),
            cancel,
            port,
            _lan: lan,
        })
    }
}
/// IPv4 (and, where possible, IPv6) listeners on the first free port from
/// `port`.
fn listen(port: u16) -> Result<(Vec<TcpListener>, u16)> {
    let mut last = None;
    for candidate in port..=port.saturating_add(wire::PORT_FALLBACKS) {
        match std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, candidate)) {
            Ok(v4) => {
                v4.set_nonblocking(true)?;
                let mut listeners = vec![TcpListener::from_std(v4)?];
                if let Ok(v6) = std::net::TcpListener::bind((Ipv6Addr::UNSPECIFIED, candidate)) {
                    v6.set_nonblocking(true)?;
                    listeners.push(TcpListener::from_std(v6)?);
                }
                return Ok((listeners, candidate));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => last = Some(error),
            Err(error) => {
                return Err(error).with_context(|| format!("无法监听直连端口 {candidate}"));
            }
        }
    }
    Err(last.map_or_else(|| anyhow::anyhow!("没有可用端口"), anyhow::Error::from)).with_context(
        || {
            format!(
                "直连端口 {port}–{} 均被占用",
                port.saturating_add(wire::PORT_FALLBACKS)
            )
        },
    )
}

struct Shared<C> {
    client: C,
    records: store::Store,
    router: Arc<Router>,
    tls: tokio_rustls::TlsAcceptor,
    local: LocalDevice,
    port: u16,
    cancel: CancellationToken,
    pending: Arc<tokio::sync::Semaphore>,
    own_refreshed: std::sync::Mutex<Option<std::time::Instant>>,
    pairing: std::sync::Mutex<PairingLimits>,
}

/// Pairing requests pop up on the host's screen: at most one every few
/// seconds, none from a device for a minute after this side said no, and
/// none at all for a while after any no (new keys cost nothing).
#[derive(Default)]
struct PairingLimits {
    last: Option<std::time::Instant>,
    declined: std::collections::HashMap<String, std::time::Instant>,
    any_declined: Option<std::time::Instant>,
}

const PAIRING_SPACING: Duration = Duration::from_secs(3);
const PAIRING_DECLINED: Duration = Duration::from_secs(60);
const PAIRING_AFTER_ANY_DECLINE: Duration = Duration::from_secs(30);

/// What an authorised controller may do.
struct Authorized {
    relation: Relation,
    grants: Vec<String>,
    key: Option<[u8; 32]>,
}

/// A refused handshake step, reported to the controller. The controller
/// shows a text for the code and `details.reason`; the message is for logs.
#[derive(Debug)]
struct Refused(farwing_protocol::ErrorBody);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.0.message, self.0.code)
    }
}
impl std::error::Error for Refused {}

fn refuse(code: ErrorCode, message: &str) -> anyhow::Error {
    Refused(refusal(code, message)).into()
}

/// A refusal whose code covers several cases: `details` names the reason
/// (`farwing_protocol::error::reason`) and its parameters.
fn refuse_with(code: ErrorCode, message: &str, details: serde_json::Value) -> anyhow::Error {
    Refused(refusal(code, message).with_details(details)).into()
}

impl<C: Client> super::lan::Announcer for Shared<C> {
    /// Only whether visitors are accepted: not whether it is signed in or
    /// shared with friends.
    fn announcement(&self) -> Option<(LocalDevice, u16, Vec<String>)> {
        let methods = self
            .methods()
            .into_iter()
            .filter(|m| m == method::ASSIST)
            .collect();
        self.client
            .requested()
            .then(|| (self.local.clone(), self.port, methods))
    }
}

impl<C: Client> Shared<C> {
    fn new(
        client: C,
        router: Arc<Router>,
        records: store::Store,
        local: LocalDevice,
        tls: tokio_rustls::TlsAcceptor,
        port: u16,
    ) -> Arc<Self> {
        router.set_port(Some(port));
        Arc::new(Self {
            client,
            records,
            router,
            tls,
            local,
            port,
            cancel: CancellationToken::new(),
            pending: Arc::new(tokio::sync::Semaphore::new(wire::MAX_PENDING)),
            own_refreshed: std::sync::Mutex::new(None),
            pairing: std::sync::Mutex::new(PairingLimits::default()),
        })
    }

    async fn accept(self: Arc<Self>, listener: TcpListener) {
        loop {
            let accepted = tokio::select! {
                _ = self.cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let (stream, peer) = match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    tracing::debug!(%error, "direct accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let Ok(permit) = Arc::clone(&self.pending).try_acquire_owned() else {
                tracing::warn!("too many direct handshakes; connection dropped");
                continue;
            };
            let shared = Arc::clone(&self);
            tokio::spawn(async move {
                if let Err(error) = shared.serve(stream, peer, permit).await {
                    tracing::info!(error = %format!("{error:#}"), "direct connection ended");
                }
            });
        }
    }

    /// Methods this host accepts right now (`docs/access-model.md` §2.2).
    fn methods(&self) -> Vec<String> {
        let mut methods = Vec::new();
        if let Some(user) = self.client.account_user_id() {
            methods.push(method::OWN.to_owned());
            if !self
                .records
                .friend_devices(&user, &self.local.identity.device_id)
                .is_empty()
            {
                methods.push(method::FRIEND.to_owned());
            }
        }
        methods.push(method::TRUSTED.to_owned());
        if self.client.assistance().settings().enabled {
            methods.push(method::ASSIST.to_owned());
        }
        methods
    }

    async fn serve(
        self: Arc<Self>,
        stream: TcpStream,
        peer: SocketAddr,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<()> {
        let _ = stream.set_nodelay(true);
        let handshake = Duration::from_millis(wire::HANDSHAKE_TIMEOUT_MS);
        let tls = timeout(handshake, self.tls.accept(stream))
            .await
            .context("TLS 握手超时")?
            .context("TLS 握手失败")?;
        let ekm = super::exported_key(tls.get_ref().1)?;
        let (mut reader, mut writer) = tokio::io::split(tls);
        let (hello, authorized, start_id, start) =
            match self.handshake(&mut reader, &mut writer, &ekm, peer).await {
                Ok(Some(result)) => result,
                // Paired: no session follows.
                Ok(None) => return Ok(()),
                Err(error) => {
                    if let Some(Refused(body)) = error.downcast_ref::<Refused>() {
                        let _ =
                            write_frame(&mut writer, &Envelope::error(None, body.clone())).await;
                    }
                    return Err(error);
                }
            };
        drop(permit);
        self.bridge(reader, writer, hello, authorized, start_id, start, peer)
            .await
    }

    async fn read<R: AsyncRead + Unpin>(&self, reader: &mut R, wait: Duration) -> Result<Envelope> {
        tokio::select! {
            _ = self.cancel.cancelled() => bail!("被控端已停止直连"),
            frame = timeout(wait, read_frame(reader)) => frame
                .context("等待对端消息超时")??
                .context("对端关闭了连接"),
        }
    }

    async fn handshake<R, W>(
        &self,
        reader: &mut R,
        writer: &mut W,
        ekm: &[u8],
        peer: SocketAddr,
    ) -> Result<Option<(DirectHello, Authorized, String, SessionStart)>>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let step = Duration::from_millis(wire::HANDSHAKE_TIMEOUT_MS);
        let message = self.read(reader, step).await?;
        ensure!(message.kind == dtypes::HELLO, "对端未发送身份");
        let mut hello: DirectHello = message.body().context("对端身份格式无效")?;
        super::verify_hello(&hello, ROLE_CONTROLLER, ekm)?;
        hello.name = super::sanitize_name(&hello.name);
        ensure!(
            hello.public_key != self.local.identity.public_key(),
            "不能直连本机自己"
        );
        if !self.client.is_active() || !self.client.requested() {
            return Err(refuse(ErrorCode::HostDisabled, "host access is off"));
        }
        // Before access the controller learns only the key it talks to (and
        // whether that key already admits it): its name, system, version
        // and what it accepts come with `direct.authorized`.
        let mut mine = super::hello(&self.local, ROLE_HOST, ekm, Vec::new(), self.port);
        mine.name.clear();
        mine.version.clear();
        mine.platform = farwing_protocol::Platform::Unknown;
        mine.admits = self.admits(&hello);
        write_frame(writer, &Envelope::new(dtypes::HELLO, &mine)).await?;
        tracing::info!(%peer, device = %hello.device_id, "direct controller identified");
        let authorized = loop {
            let message = self.read(reader, step).await?;
            match message.kind.as_str() {
                dtypes::AUTH => break self.by_key(&hello).await?,
                dtypes::PAIR => {
                    let request: DirectPair = message.body().context("配对请求格式无效")?;
                    self.pair(reader, writer, ekm, &hello, &request).await?;
                    return Ok(None);
                }
                dtypes::PAKE => {
                    let pake: DirectPake = message.body().context("PAKE 消息格式无效")?;
                    break match pake.kind.as_str() {
                        pake_kind::ASSIST => {
                            self.assist(reader, writer, ekm, &hello, &pake).await?
                        }
                        _ => {
                            return Err(refuse(
                                ErrorCode::BadRequest,
                                "unknown authentication method",
                            ));
                        }
                    };
                }
                types::PING => {
                    write_frame(
                        writer,
                        &Envelope {
                            kind: types::PONG.into(),
                            ..message
                        },
                    )
                    .await?;
                }
                _ => {
                    return Err(refuse(
                        ErrorCode::BadRequest,
                        "unexpected handshake message",
                    ));
                }
            }
        };
        tracing::info!(
            device = %hello.device_id,
            relation = ?authorized.relation,
            "direct controller authorized"
        );
        write_frame(
            writer,
            &Envelope::new(
                dtypes::AUTHORIZED,
                DirectAuthorized {
                    relation: authorized.relation,
                    grants: authorized.grants.clone(),
                    name: self.local.name.clone(),
                    platform: crate::product::platform(),
                    version: crate::product::version().to_owned(),
                },
            ),
        )
        .await?;
        let message = loop {
            let message = self.read(reader, START_TIMEOUT).await?;
            match message.kind.as_str() {
                types::SESSION_START => break message,
                types::PING => {
                    write_frame(
                        writer,
                        &Envelope {
                            kind: types::PONG.into(),
                            ..message
                        },
                    )
                    .await?;
                }
                _ => {
                    return Err(refuse(
                        ErrorCode::BadRequest,
                        "unexpected handshake message",
                    ));
                }
            }
        };
        let id = message.id.clone().context("session.start 缺少请求 ID")?;
        let start: SessionStart = message.body().context("session.start 格式无效")?;
        ensure!(
            farwing_protocol::ids::is_uuid(&start.attempt_id),
            "session.start 缺少尝试 ID"
        );
        Ok(Some((hello, authorized, id, start)))
    }

    /// Present the authorised session to the host and relay its messages
    /// until either side ends it.
    #[allow(clippy::too_many_arguments)]
    async fn bridge<R, W>(
        &self,
        reader: R,
        mut writer: W,
        hello: DirectHello,
        authorized: Authorized,
        start_id: String,
        start: SessionStart,
        peer: SocketAddr,
    ) -> Result<()>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let sid = uuid::Uuid::new_v4().to_string();
        let participant_id = uuid::Uuid::new_v4().to_string();
        let purpose = start.purpose.unwrap_or(Purpose::Desktop);
        let assist = authorized.relation == Relation::Assist;
        let incoming = SessionIncoming {
            participant_id: participant_id.clone(),
            attempt_id: start.attempt_id.clone(),
            visit: start.visit.clone(),
            purpose,
            relation: authorized.relation,
            // Assistance capabilities come from the host's template.
            grants: if assist {
                Vec::new()
            } else {
                authorized.grants.clone()
            },
            controller: ControllerInfo {
                device_id: hello.device_id.clone(),
                alias: hello.name.clone(),
                user_id: String::new(),
                username: String::new(),
                nickname: hello.name.clone(),
                platform: hello.platform,
                version: hello.version.clone(),
                public_key: hello.public_key.clone(),
                caps_limit: None,
            },
            options: start.options,
            ice_servers: Vec::new(),
            force_relay: false,
            relay: Default::default(),
            forward: false,
            budget_kbps: 0,
        };
        let (sender, mut outgoing) = mpsc::unbounded_channel();
        self.router.register(&sid, sender);
        if let Some(key) = authorized.key {
            self.router.set_session_key(&sid, key);
        }
        self.router
            .inject(Envelope::new(types::SESSION_INCOMING, &incoming).with_sid(&sid));
        let started = SessionStarted {
            participant_id,
            session_id: sid.clone(),
            ice_servers: Vec::new(),
            force_relay: false,
            relay: Default::default(),
            host: PeerIdentity {
                device_id: self.local.identity.device_id.clone(),
                public_key: self.local.identity.public_key(),
            },
            relation: authorized.relation,
            grants: authorized.grants,
        };
        let result = async {
            write_frame(&mut writer, &Envelope::ack(&start_id, &started)).await?;
            tracing::info!(%peer, device = %hello.device_id, ?purpose, "direct session started");
            let mut stream = farwing_net::signal::DirectStream::new(reader, writer);
            let ended = |why: &str| {
                Envelope::new(types::SESSION_ENDED, SessionEnd { reason: why.to_owned() }).with_sid(&sid)
            };
            loop {
                tokio::select! {
                    frame = stream.next() => match frame {
                        Ok(Some(envelope)) => match envelope.kind.as_str() {
                            types::RTC_OFFER | types::RTC_CANDIDATE
                                if envelope.sid.as_deref() == Some(sid.as_str()) =>
                            {
                                self.router.inject(envelope);
                            }
                            types::SESSION_END => {
                                self.router.inject(ended(reason::CONTROLLER_LEFT));
                                break;
                            }
                            _ => {}
                        },
                        Ok(None) | Err(_) => {
                            self.router.inject(ended(reason::CONTROLLER_LEFT));
                            break;
                        }
                    },
                    envelope = outgoing.recv() => match envelope {
                        Some(envelope) if envelope.kind == types::SESSION_END => {
                            // The host ended this participant; tell the
                            // controller as the server would.
                            let why = envelope.body::<SessionEnd>().map(|e| e.reason).unwrap_or_default();
                            let _ = stream.send(ended(&why));
                            break;
                        }
                        Some(envelope) => { let _ = stream.send(envelope); }
                        None => break,
                    },
                    _ = self.cancel.cancelled() => {
                        let _ = stream.send(ended(reason::HOST_CLOSED));
                        self.router.inject(ended(reason::HOST_CLOSED));
                        break;
                    }
                }
            }
            stream.close(Duration::from_secs(2)).await;
            Ok(())
        }
        .await;
        self.router.unregister(&sid);
        tracing::info!(device = %hello.device_id, "direct session closed");
        result
    }
}
