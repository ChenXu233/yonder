//! Ticket and connection ownership shared by standalone viewers and hosting devices.
use super::{
    Disconnect, PresenceEvent, PresenceRetry, PresenceState, note_device_push, run_account,
};
use crate::account::{
    api::RealtimeTicket,
    client::AccountClient,
    device_change::{ChangeKind, DeviceChange},
    notices,
    server_changed::ServerUpdates,
};
use crate::session::signal::{SignalPushHandler, SignalRole, SignalSession, SocketState};
use anyhow::Result;
use farwing_protocol::realtime::{Envelope, types};
use std::sync::{Arc, mpsc::Sender};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Settings for one application's signalling connections.
#[derive(Clone, Copy)]
pub struct Profile {
    pub server: ServerUpdates,
    /// Called after the first hello of each new connection, before publishing it.
    pub start_network: fn(),
}

/// The account or guest whose device owns the connection. An account alone
/// needs no native host, media peer or incoming-session implementation.
pub trait Endpoint: Clone + Send + Sync + 'static {
    type Client: AccountClient;

    fn account_client(&self) -> Option<Arc<Self::Client>>;
    fn ended(&self) -> CancellationToken;
    fn ticket(&self) -> impl Future<Output = Result<RealtimeTicket>> + Send;
    fn wait_requested(&self) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Ok(()))
    }
    fn online(&self, _online: bool) {}
    fn refresh_access(&self) {}
    /// Consume host-only pushes before the common device-change handler.
    fn host_push(&self, _push: &Envelope, _cancel: &CancellationToken) -> bool {
        false
    }
}

impl<C: AccountClient> Endpoint for Arc<C> {
    type Client = C;
    fn account_client(&self) -> Option<Arc<C>> {
        Some(Arc::clone(self))
    }
    fn ended(&self) -> CancellationToken {
        self.account().ended()
    }
    async fn ticket(&self) -> Result<RealtimeTicket> {
        self.account()
            .request_waiting(|api| async move { api.presence_ticket().await })
            .await
    }
}

/// The host keeps direct participants alive while the account reconnects.
pub trait Participants: Send {
    fn while_connecting<F: Future<Output: Send> + Send>(
        &mut self,
        until: F,
    ) -> impl Future<Output = Result<F::Output>> + Send {
        async move { Ok(until.await) }
    }
    fn attach(&mut self, _signal: &mut SignalSession) {}
    fn run(
        &mut self,
        signal: &mut SignalSession,
        watch: impl Future<Output = ()> + Send,
        _cancel: &CancellationToken,
    ) -> impl Future<Output = Result<()>> + Send {
        run_account(signal, watch)
    }
}

struct AccountOnly;
impl Participants for AccountOnly {}

impl Profile {
    /// The same endpoint migration and certificate checks apply to all signal roles.
    pub async fn connect(
        self,
        ticket: RealtimeTicket,
        role: SignalRole,
        cancel: &CancellationToken,
        observer: Option<SignalPushHandler>,
    ) -> Result<SignalSession> {
        let session = SignalSession::connect(ticket, role, cancel, observer, async |ticket| {
            let server = (self.server.load)()?.ok_or(crate::account::server::NoServer)?;
            Ok(self
                .server
                .follow_endpoint(&server, ticket)
                .await
                .unwrap_or(server))
        })
        .await?;
        (self.start_network)();
        Ok(session)
    }

    pub async fn serve_account<C: AccountClient>(
        self,
        account: Arc<C>,
        events: &Sender<PresenceEvent>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        self.serve(&account, &mut AccountOnly, false, events, cancel)
            .await
    }

    pub async fn serve(
        self,
        owner: &impl Endpoint,
        participants: &mut impl Participants,
        direct: bool,
        events: &Sender<PresenceEvent>,
        task_cancel: &CancellationToken,
    ) -> Result<()> {
        let mut policy = PresenceRetry::default();
        loop {
            tokio::select! {
                biased;
                _ = task_cancel.cancelled() => return Ok(()),
                result = owner.wait_requested() => result?,
            }
            let _ = events.send(PresenceEvent::State(policy.state()));
            let request = participants
                .while_connecting(async {
                    tokio::select! {
                        _ = task_cancel.cancelled() => None,
                        result = owner.ticket() => Some(result),
                    }
                })
                .await?;
            let Some(request) = request else {
                return Ok(());
            };
            let delay = match request {
                Ok(room) => {
                    policy.room_response(&room);
                    let room_cancel = task_cancel.child_token();
                    let observer = push_handler(
                        owner.clone(),
                        self.server,
                        events.clone(),
                        room_cancel.clone(),
                    );
                    let session = participants
                        .while_connecting(self.connect(
                            room,
                            SignalRole::Presence,
                            &room_cancel,
                            Some(observer),
                        ))
                        .await?;
                    let result = match session {
                        Ok(session) => {
                            connected(owner, participants, direct, session, events, task_cancel)
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    room_cancel.cancel();
                    owner.online(false);
                    if task_cancel.is_cancelled() {
                        return Ok(());
                    }
                    match after_disconnect(&mut policy, owner, events, result).await? {
                        Some(delay) => delay,
                        None => return Ok(()),
                    }
                }
                Err(error) => {
                    let Some(delay) = policy.ticket_failed(&error, direct) else {
                        return Err(error);
                    };
                    let warning = crate::i18n::t().session.warning_presence_request_failed;
                    let _ = events.send(PresenceEvent::Warning(warning(&format!("{error:#}"))));
                    delay
                }
            };
            participants
                .while_connecting(async {
                    tokio::select! {
                        _ = task_cancel.cancelled() => (),
                        _ = crate::session::reconnect::wait(delay) => (),
                    }
                })
                .await?;
        }
    }
}

async fn after_disconnect(
    policy: &mut PresenceRetry,
    owner: &impl Endpoint,
    events: &Sender<PresenceEvent>,
    result: Result<()>,
) -> Result<Option<Duration>> {
    let delay = match policy.disconnected(&result) {
        Disconnect::CheckAccount => {
            if let Some(client) = owner.account_client() {
                let _ = client.account().account_info().await;
            }
            return Err(Disconnect::session_ended());
        }
        Disconnect::Stop => return result.map(|_| None),
        Disconnect::Retry(delay) => delay,
    };
    if let Err(error) = result {
        let warning = crate::i18n::t().session.warning_presence_lost;
        let _ = events.send(PresenceEvent::Warning(warning(&format!("{error:#}"))));
    }
    let _ = events.send(PresenceEvent::State(PresenceState::Reconnecting));
    Ok(Some(delay))
}

async fn connected(
    owner: &impl Endpoint,
    participants: &mut impl Participants,
    direct: bool,
    mut session: SignalSession,
    events: &Sender<PresenceEvent>,
    cancel: &CancellationToken,
) -> Result<()> {
    participants.attach(&mut session);
    #[cfg(feature = "controller")]
    let _carrier = owner.account_client().and_then(|client| {
        let account = client.account();
        session.carry_controller_sessions(&account.device_id(), account.user_id())
    });
    if direct && owner.account_client().is_some() {
        owner.refresh_access();
    }
    owner.online(true);
    let _ = events.send(PresenceEvent::State(PresenceState::Online));
    let watch = watch_connection(session.socket_state(), events, cancel, |online| {
        owner.online(online)
    });
    let result = participants.run(&mut session, watch, cancel).await;
    tracing::debug!("device presence: closing the server connection");
    let closed = session.close().await;
    result.and(closed)
}

fn push_handler(
    owner: impl Endpoint,
    server: ServerUpdates,
    events: Sender<PresenceEvent>,
    cancel: CancellationToken,
) -> SignalPushHandler {
    let ended = owner.ended();
    let client = owner.account_client();
    Arc::new(move |push| {
        if cancel.is_cancelled() || ended.is_cancelled() || server.push(push) {
            return;
        }
        if client.is_some()
            && matches!(
                push.kind.as_str(),
                types::FRIEND_CHANGED | types::DEVICE_CHANGED
            )
        {
            owner.refresh_access();
        }
        if matches!(push.kind.as_str(), types::NOTICE | types::FRIEND_CHANGED) {
            notices::pushed();
            return;
        }
        if owner.host_push(push, &cancel) {
            return;
        }
        let Some(client) = &client else { return };
        let account = client.account();
        let change = match DeviceChange::parse(push) {
            Ok(Some(change)) => change,
            Ok(None) => return,
            Err(_) => {
                tracing::warn!("discarded malformed device push");
                return;
            }
        };
        if change.kind == ChangeKind::Removed && change.id == account.device_id() {
            // Credential I/O runs in the owner task, never on the socket worker.
            tracing::info!(
                "current device was removed from the account; retiring account generation"
            );
            account.retire();
        } else {
            note_device_push();
            let _ = events.send(PresenceEvent::DeviceChanged(change));
        }
    })
}

async fn watch_connection(
    mut state: tokio::sync::watch::Receiver<SocketState>,
    events: &Sender<PresenceEvent>,
    cancel: &CancellationToken,
    online: impl Fn(bool),
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            changed = state.changed() => {
                if changed.is_err() {
                    // Let the message reader report the worker's terminal error.
                    cancel.cancelled().await;
                    break;
                }
                let socket = *state.borrow_and_update();
                online(socket == SocketState::Connected);
                let presence = match socket {
                    SocketState::Connected => PresenceState::Online,
                    SocketState::Connecting | SocketState::Reconnecting => PresenceState::Reconnecting,
                    SocketState::Closed => PresenceState::Offline,
                };
                let _ = events.send(PresenceEvent::State(presence));
            }
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn socket_updates_track_reconnection_and_leave_terminal_errors_to_the_reader() {
    let (state, receiver) = tokio::sync::watch::channel(SocketState::Connected);
    let (events, changes) = std::sync::mpsc::channel();
    let cancel = CancellationToken::new();
    let online = std::cell::Cell::new(true);
    let watch = watch_connection(receiver, &events, &cancel, |up| online.set(up));
    tokio::pin!(watch);
    for socket in [
        SocketState::Reconnecting,
        SocketState::Connected,
        SocketState::Closed,
    ] {
        state.send(socket).unwrap();
        tokio::select! {
            biased;
            _ = &mut watch => panic!("socket watcher stopped early"),
            _ = tokio::task::yield_now() => {}
        }
        let PresenceEvent::State(presence) = changes.try_recv().unwrap() else {
            panic!("missing state")
        };
        assert!(matches!(
            (socket, presence),
            (SocketState::Reconnecting, PresenceState::Reconnecting)
                | (SocketState::Connected, PresenceState::Online)
                | (SocketState::Closed, PresenceState::Offline)
        ));
        assert_eq!(online.get(), socket == SocketState::Connected);
    }
    drop(state);
    tokio::select! {
        biased;
        _ = &mut watch => panic!("the message reader must report the terminal error"),
        _ = tokio::task::yield_now() => {}
    }
    cancel.cancel();
    watch.await;
}
