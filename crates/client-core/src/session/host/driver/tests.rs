use super::*;
use crate::account::api::ClientIdentity;
use crate::features::host::access::{Authority, Control, Grants, Lease, Registry};
use crate::session::host::tests::{device, request};
use farwing_protocol::api::Purpose;
use farwing_protocol::caps;
use farwing_protocol::realtime::{Candidate, SessionPermissions};
use std::sync::Mutex;
use uuid::Uuid;

// Run the real driver, lease registry and signalling router without native media.
#[derive(Clone)]
struct Host {
    identity: ClientIdentity,
    state: Arc<Mutex<(Authority, Registry<()>)>>,
    desired: watch::Sender<Option<AccessRequest>>,
}

#[derive(Clone)]
struct Permission {
    host: Host,
    lease: Lease,
    grants: Grants,
}

impl Access for Permission {
    fn requested(&self) -> bool {
        let state = self.host.state.lock().unwrap();
        state.1.current(&state.0, self.lease)
    }
    fn update(&self, _: bool, _: &str) {}
    fn fail(&self, message: String) {
        panic!("{message}")
    }
    fn for_assistance(&self) -> Self {
        unreachable!()
    }
    fn assist_grants(&self) -> Vec<String> {
        unreachable!()
    }
    fn camera_allowed(&self) -> bool {
        true
    }
    fn files_allowed(&self) -> bool {
        false
    }
    fn ports_allowed(&self) -> bool {
        false
    }
    fn bind(&self, grants: Vec<String>, limit: Option<&[String]>) -> Self {
        let mut bound = self.clone();
        bound.grants.bind(&grants);
        bound.grants.set_limit(limit);
        bound
    }
    fn grants(&self) -> Vec<String> {
        self.grants.effective(Control::default())
    }
    fn set_grants(&self, grants: Vec<String>) {
        self.grants.replace(&grants)
    }
    fn granted(&self, cap: &str) -> bool {
        self.grants.granted(cap, Control::default)
    }
}

impl Backend for Host {
    type Access = Permission;
    type Peer = Peer;
    type Layout = ();

    fn subscribe(&self) -> watch::Receiver<Option<AccessRequest>> {
        self.desired.subscribe()
    }
    fn lease(&self, request: &AccessRequest) -> Permission {
        Permission {
            host: self.clone(),
            lease: request.lease(),
            grants: Grants::default(),
        }
    }
    fn requested(&self) -> bool {
        self.state.lock().unwrap().0.requested()
    }
    fn end_reason(&self) -> &'static str {
        self.state.lock().unwrap().0.end_reason()
    }
    fn disabled(&self, _: String) {}
    fn status_message(&self) -> String {
        String::new()
    }
    fn media_error(&self) -> Option<String> {
        None
    }
    async fn invalidate_media(&self) {
        unreachable!()
    }
    fn room_closed(&self) {
        assert!(self.state.lock().unwrap().1.is_empty())
    }

    fn is_active(&self) -> bool {
        self.state.lock().unwrap().0.active()
    }
    fn offline(&self) -> bool {
        true
    }
    fn is_guest(&self) -> bool {
        false
    }
    fn client_identity(&self) -> Result<ClientIdentity> {
        Ok(self.identity.clone())
    }
    fn take_admission(&self, _: &str) -> Option<Option<[u8; 32]>> {
        None
    }
    fn accepting_direct(&self) -> bool {
        true
    }
    fn trusted_grants(&self, _: &str, _: &str) -> Option<Vec<String>> {
        None
    }
    fn no_longer_trusted(&self, _: &str) -> bool {
        false
    }
    fn desired_policy(&self) -> DevicePolicy {
        DevicePolicy::default()
    }
    fn published_policy(&self) -> DevicePolicy {
        DevicePolicy::default()
    }
    async fn publish(&self, _: DevicePolicy) -> Result<()> {
        unreachable!()
    }

    fn prepare(
        &self,
        access: &Permission,
        request: Preparation<'_>,
        _: &mut Option<()>,
    ) -> Result<impl Future<Output = Result<Peer>> + Send + 'static> {
        let mut state = self.state.lock().unwrap();
        let (authority, registry) = &mut *state;
        let lease = registry.admit(authority, access.lease, false, ())?;
        let peer = Peer {
            access: Permission {
                lease,
                ..access.clone()
            },
            cancel: request.cancel,
        };
        Ok(std::future::ready(Ok(peer)))
    }
}

struct Peer {
    access: Permission,
    cancel: CancellationToken,
}

impl MediaPeer for Peer {
    type LocalCandidate = Candidate;
    fn take_candidates(&mut self) -> mpsc::UnboundedReceiver<Candidate> {
        let (sender, receiver) = mpsc::unbounded_channel();
        sender
            .send(Candidate {
                candidate: "local".into(),
                ..Default::default()
            })
            .unwrap();
        receiver
    }
    async fn local_candidate(&self, raw: Candidate) -> Option<Candidate> {
        Some(raw)
    }
    async fn answer(&self, _: String, _: bool, _: u8) -> Result<String> {
        unreachable!()
    }
    async fn add_candidate(&self, _: Candidate) -> Result<()> {
        unreachable!()
    }
    fn set_server_budget(&self, _: u32) {
        unreachable!()
    }
    fn renew_relays(&self, _: SessionRelays) {
        unreachable!()
    }
    fn access_revoked(&self) -> bool {
        !self.access.requested()
    }
    fn ended(&self) -> bool {
        self.cancel.is_cancelled()
    }
    async fn close(self) {
        let key = self.access.lease.participant.unwrap();
        self.access
            .host
            .state
            .lock()
            .unwrap()
            .1
            .remove(key)
            .unwrap();
    }
}

fn host() -> Host {
    let mut authority = Authority::default();
    authority.restore(true, 2);
    Host {
        identity: device(),
        desired: watch::channel(authority.request()).0,
        state: Arc::new(Mutex::new((authority, Registry::default()))),
    }
}

async fn open_room() -> Result<(Room<Host>, SignalSession)> {
    let mut room = Room::new(host());
    let mut signal = SignalSession::offline(Router::new());
    room.change(&mut signal).await?;
    Ok((room, signal))
}

fn camera(sid: &str) -> Envelope {
    Envelope::new(
        types::SESSION_INCOMING,
        request(Purpose::Camera, Relation::Friend),
    )
    .with_sid(sid)
}

async fn prepare(room: &mut Room<Host>, signal: &mut SignalSession, sid: &str) -> Result<Peer> {
    room.event(&camera(sid), signal).await?;
    let (completed, result) = room.preparations.join_next().await.unwrap()?;
    assert_eq!(completed, sid);
    result
}

#[tokio::test]
async fn the_same_room_handles_direct_signalling_and_revocation_during_reconnect() -> Result<()> {
    let host = host();
    let router = Router::new();
    let sid = Uuid::new_v4().to_string();
    let (out, mut notices) = mpsc::unbounded_channel();
    router.register(&sid, out);
    let mut session = Session::new(host.clone(), Arc::clone(&router), ());
    router.inject(camera(&sid));

    let exchange = async {
        let first = session.while_connecting(notices.recv()).await?.unwrap();
        assert_eq!(first.kind, types::RTC_CANDIDATE);
        assert_eq!(first.sid.as_deref(), Some(sid.as_str()));
        assert_eq!(
            first
                .body::<farwing_protocol::realtime::RtcCandidate>()?
                .candidate
                .candidate,
            "local"
        );
        assert!(!host.state.lock().unwrap().1.is_empty());

        host.state.lock().unwrap().0.set_allowed(false);
        host.desired.send_replace(None);
        let end = session.while_connecting(notices.recv()).await?.unwrap();
        assert_eq!(end.kind, types::SESSION_END);
        assert_eq!(end.body::<SessionEnd>()?.reason, reason::REVOKED);
        assert!(host.state.lock().unwrap().1.is_empty());
        session.close().await;
        Ok(())
    };
    tokio::time::timeout(Duration::from_secs(3), exchange).await?
}

#[tokio::test]
async fn revocation_during_setup_closes_the_late_peer_and_preserves_its_neighbor() -> Result<()> {
    let (mut room, mut signal) = open_room().await?;
    let a = Uuid::new_v4().to_string();
    let b = Uuid::new_v4().to_string();
    let (out, mut notices) = mpsc::unbounded_channel();
    let router = signal.router().unwrap().clone();
    router.register(&a, out.clone());
    router.register(&b, out.clone());

    // Hold the task result until after the driver receives the revocation.
    let late = prepare(&mut room, &mut signal, &a).await?;
    let first = late.access.clone();
    let active = prepare(&mut room, &mut signal, &b).await?;
    let second = active.access.clone();
    room.prepared(b.clone(), Ok(active), &mut signal).await?;
    assert!(first.granted(caps::CAMERA) && second.granted(caps::CAMERA));

    let third = Uuid::new_v4().to_string();
    router.register(&third, out);
    let refused = room.event(&camera(&third), &mut signal).await.unwrap_err();
    assert!(refused.is::<ParticipantLimit>());
    let notice = notices.try_recv()?;
    assert_eq!(notice.sid.as_deref(), Some(third.as_str()));
    assert_eq!(notice.body::<SessionEnd>()?.reason, reason::HOST_CLOSED);

    let revoke =
        Envelope::new(types::SESSION_PERMISSIONS, SessionPermissions::default()).with_sid(&a);
    room.event(&revoke, &mut signal).await?;
    let notice = notices.try_recv()?;
    assert_eq!(notice.kind, types::SESSION_END);
    assert_eq!(notice.sid.as_deref(), Some(a.as_str()));
    assert_eq!(
        notice.body::<SessionEnd>()?.reason,
        reason::PERMISSION_REVOKED
    );
    assert!(late.cancel.is_cancelled());
    assert!(!first.granted(caps::CAMERA));
    room.prepared(a.clone(), Ok(late), &mut signal).await?;
    assert!(!first.requested());
    assert!(!room.participants.contains_key(&a));
    assert!(second.requested() && second.granted(caps::CAMERA));
    assert!(room.participants[&b].peer().is_some());

    let replacement = prepare(&mut room, &mut signal, &third).await?;
    room.prepared(third, Ok(replacement), &mut signal).await?;
    assert!(notices.try_recv().is_err());
    room.close().await;
    assert!(!second.requested());
    signal.close().await
}

#[tokio::test]
async fn losing_the_server_retains_direct_sessions_and_remote_end_has_no_echo() -> Result<()> {
    let (mut room, mut signal) = open_room().await?;
    let direct = Uuid::new_v4().to_string();
    let server = Uuid::new_v4().to_string();
    let (out, mut notices) = mpsc::unbounded_channel();
    signal.router().unwrap().register(&direct, out);
    let peer = prepare(&mut room, &mut signal, &direct).await?;
    let retained = peer.access.clone();
    room.prepared(direct.clone(), Ok(peer), &mut signal).await?;
    let peer = prepare(&mut room, &mut signal, &server).await?;
    let lost = peer.access.clone();
    room.prepared(server, Ok(peer), &mut signal).await?;

    room.retain_direct(&mut signal).await;
    assert!(retained.requested());
    assert!(!lost.requested());
    assert_eq!(room.participants.len(), 1);

    let end = Envelope::new(
        types::SESSION_ENDED,
        SessionEnd {
            reason: reason::HOST_CLOSED.into(),
        },
    )
    .with_sid(direct);
    room.event(&end, &mut signal).await?;
    assert!(!retained.requested());
    assert!(room.participants.is_empty());
    assert!(notices.try_recv().is_err());
    room.close().await;
    signal.close().await
}

#[tokio::test]
async fn local_operation_only_ends_participants_when_disconnection_is_committed() -> Result<()> {
    struct Local;
    impl LocalEvents<Host> for Local {
        type Event = bool;
        async fn next(&mut self) -> bool {
            unreachable!()
        }
        async fn handle(
            &mut self,
            committed: bool,
            _: Host,
            disconnect: impl Future<Output = ()> + Send,
        ) {
            if committed {
                disconnect.await;
            }
        }
    }

    let (mut room, mut signal) = open_room().await?;
    let (out, mut notices) = mpsc::unbounded_channel();
    let mut sessions = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let sid = Uuid::new_v4().to_string();
        signal.router().unwrap().register(&sid, out.clone());
        let peer = prepare(&mut room, &mut signal, &sid).await?;
        sessions.insert(sid.clone());
        room.prepared(sid, Ok(peer), &mut signal).await?;
    }
    room.apply(Event::Local(false), &mut signal, &mut Local)
        .await?;
    assert_eq!(room.participants.len(), 2);
    assert!(notices.try_recv().is_err());
    room.apply(Event::Local(true), &mut signal, &mut Local)
        .await?;
    assert!(room.participants.is_empty());
    for expected in sessions {
        let notice = notices.try_recv()?;
        assert_eq!(notice.sid.as_deref(), Some(expected.as_str()));
        assert_eq!(notice.body::<SessionEnd>()?.reason, reason::HOST_CLOSED);
    }
    assert!(room.authorization.as_ref().unwrap().requested());
    room.close().await;
    signal.close().await
}

#[tokio::test]
async fn closing_drains_a_peer_that_finished_before_its_result_was_handled() -> Result<()> {
    let (mut room, mut signal) = open_room().await?;
    let sid = Uuid::new_v4().to_string();
    let peer = prepare(&mut room, &mut signal, &sid).await?;
    let access = peer.access.clone();
    let cancel = peer.cancel.clone();
    let completed = room.preparations.spawn(async move { (sid, Ok(peer)) });
    while !completed.is_finished() {
        tokio::task::yield_now().await;
    }
    assert!(access.requested());
    room.close().await;
    assert!(cancel.is_cancelled());
    assert!(!access.requested());
    signal.close().await
}
