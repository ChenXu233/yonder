//! A host room survives individual server connections. Each participant has
//! an independently cancellable setup and a single owner of its live peer.
use super::{Access, Admissions, Attempt, Backend, LocalEvents, MediaPeer, Preparation, RemoteRtc};
use crate::account::api::DevicePolicy;
use crate::features::host::access::{AccessRequest, ParticipantLimit};
use crate::i18n::t;
use crate::session::presence::{Participants, refuse_incoming};
use crate::session::signal::{SignalSession, router::Router};
use crate::transport::direct::listener::with_session_ports;
use anyhow::{Context, Result};
use farwing_protocol::api::Relation;
use farwing_protocol::realtime::{Envelope, SessionEnd, SessionRelays, reason, types};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

pub struct Session<B: Backend, L = ()> {
    room: Room<B>,
    events: L,
    local: SignalSession,
    router: Arc<Router>,
}

impl<B: Backend, L: LocalEvents<B>> Session<B, L> {
    pub fn new(backend: B, router: Arc<Router>, events: L) -> Self {
        Self {
            room: Room::new(backend),
            events,
            local: SignalSession::offline(Arc::clone(&router)),
            router,
        }
    }

    pub async fn serve_offline(&mut self, cancel: &CancellationToken) -> Result<()> {
        self.room
            .run(&mut self.local, &mut self.events, cancel.cancelled())
            .await
    }

    pub async fn close(self) {
        self.room.close().await;
        tracing::info!("host presence closing: local signalling");
        let _ = self.local.close().await;
    }
}

impl<B: Backend, L: LocalEvents<B>> Participants for Session<B, L> {
    async fn while_connecting<F: Future<Output: Send> + Send>(
        &mut self,
        until: F,
    ) -> Result<F::Output> {
        self.room
            .run(&mut self.local, &mut self.events, until)
            .await
    }
    fn attach(&mut self, signal: &mut SignalSession) {
        signal.attach_router(Arc::clone(&self.router));
        self.room.server_connected();
    }
    async fn run(
        &mut self,
        signal: &mut SignalSession,
        watch: impl Future<Output = ()> + Send,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let result = self.room.run(signal, &mut self.events, watch).await;
        if !cancel.is_cancelled() {
            self.room.retain_direct(&mut self.local).await;
        }
        result
    }
}

enum Event<P: MediaPeer, E> {
    Change,
    Candidate(String, P::LocalCandidate),
    Poll,
    Prepared(String, Result<P>),
    Local(E),
}

struct Participant<B: Backend> {
    attempt: Attempt,
    granted: B::Access,
    stage: Stage<B::Peer>,
}

enum Stage<P> {
    Preparing(CancellationToken),
    Connected(P),
}

impl<B: Backend> Participant<B> {
    fn peer(&self) -> Option<&B::Peer> {
        match &self.stage {
            Stage::Preparing(_) => None,
            Stage::Connected(peer) => Some(peer),
        }
    }

    async fn stop(self) {
        match self.stage {
            Stage::Preparing(cancel) => cancel.cancel(),
            Stage::Connected(peer) => peer.close().await,
        }
    }
}

type LocalCandidate<B> = <<B as Backend>::Peer as MediaPeer>::LocalCandidate;

struct Room<B: Backend> {
    client: B,
    desired: watch::Receiver<Option<AccessRequest>>,
    authorization: Option<B::Access>,
    participants: BTreeMap<String, Participant<B>>,
    preparations: tokio::task::JoinSet<(String, Result<B::Peer>)>,
    candidate_tx: mpsc::UnboundedSender<(String, LocalCandidate<B>)>,
    candidates: mpsc::UnboundedReceiver<(String, LocalCandidate<B>)>,
    displays: Option<B::Layout>,
    initialized: bool,
    policy_sync: Option<tokio::task::JoinHandle<()>>,
    admissions: Admissions,
    republish: bool,
}

/// The "direct connections only" notice, in whichever language it was set.
fn is_direct_only(message: &str) -> bool {
    crate::i18n::Language::ALL
        .iter()
        .any(|language| crate::i18n::messages(*language).session.host_direct_only == message)
}

/// Tell the server whether this host accepts connections. An unreachable
/// server holds requests until it returns; that must not hold this session
/// (direct connections, closing it on exit) for longer than this.
async fn publish(client: &impl Backend, allowed: bool, wait: Duration) -> Result<()> {
    tokio::time::timeout(
        wait,
        client.publish(DevicePolicy {
            control: allowed,
            ..client.desired_policy()
        }),
    )
    .await
    .unwrap_or_else(|_| {
        Err(crate::account::api::ApiFailure::new(
            crate::account::api::ErrorCode::Network,
            "timed out",
        )
        .with_reason(farwing_protocol::error::reason::TIMED_OUT)
        .into())
    })
}
/// Withdrawing waits briefly: `sync_policy` publishes what is still due once
/// the server answers, and a host that left is offline there anyway.
const WITHDRAW_WAIT: Duration = Duration::from_secs(3);

impl<B: Backend> Room<B> {
    fn new(client: B) -> Self {
        let (candidate_tx, candidates) = mpsc::unbounded_channel();
        Self {
            desired: client.subscribe(),
            client,
            authorization: None,
            participants: BTreeMap::new(),
            preparations: tokio::task::JoinSet::new(),
            candidate_tx,
            candidates,
            displays: None,
            initialized: false,
            policy_sync: None,
            admissions: Admissions::default(),
            republish: false,
        }
    }
    /// The host session outlives the connection: direct participants stay
    /// while the server connection is replaced.
    async fn run<F: Future>(
        &mut self,
        signal: &mut SignalSession,
        events: &mut impl LocalEvents<B>,
        until: F,
    ) -> Result<F::Output> {
        tokio::pin!(until);
        let mut finished = None;
        // `until` keeps being polled while an event is handled: a handler can
        // wait for what `until` holds (the account or guest API while it asks
        // for a presence ticket), which would otherwise never be released.
        macro_rules! polling_until {
            ($work:expr) => {{
                let work = $work;
                tokio::pin!(work);
                loop {
                    tokio::select! {
                        biased;
                        result = &mut work => break result,
                        output = &mut until, if finished.is_none() => finished = Some(output),
                    }
                }
            }};
        }
        loop {
            if let Some(output) = finished.take() {
                return Ok(output);
            }
            tokio::select! {
                biased;
                output = &mut until => return Ok(output),
                event = self.next(events) => polling_until!(self.apply(event, signal, events))?,
                incoming = signal.next_presence() => match incoming? {
                    None => {},
                    Some(envelope) => {
                        if let Err(error) = polling_until!(self.event(&envelope, signal)) {
                            tracing::warn!(%error, kind = %envelope.kind, "host realtime event rejected");
                        }
                    }
                },
            }
        }
    }

    /// A server connection is (back) up: publish that this host accepts
    /// connections, as each new presence connection did before direct
    /// sessions kept the host session alive across reconnects.
    fn server_connected(&mut self) {
        let republish = std::mem::take(&mut self.republish);
        if (republish || self.authorization.is_some()) && !self.client.offline() {
            self.policy_sync = None;
            let client = self.client.clone();
            let lease = self.authorization.clone();
            self.policy_sync = Some(tokio::spawn(async move {
                match client
                    .publish(DevicePolicy {
                        control: true,
                        ..client.desired_policy()
                    })
                    .await
                {
                    // The server is back: drop the direct-only notice.
                    Ok(()) => {
                        if let Some(lease) = lease
                            && lease.requested()
                            && is_direct_only(&client.status_message())
                        {
                            lease.update(true, t().features.host_waiting);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(error = %format!("{error:#}"), "device policy publication failed");
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                }
            }));
        }
    }

    /// The server connection was lost for good: its participants cannot be
    /// reached any more; direct participants stay.
    async fn retain_direct(&mut self, signal: &mut SignalSession) {
        let lost: Vec<_> = self
            .participants
            .keys()
            .filter(|sid| !signal.is_direct(sid))
            .cloned()
            .collect();
        for sid in lost {
            self.remove(&sid, signal, None).await;
        }
    }

    /// Publish local permission changes the server enforces before sessions.
    fn sync_policy(&mut self) {
        if self
            .policy_sync
            .as_ref()
            .is_some_and(|task| !task.is_finished())
            || !self.client.is_active()
            || self.client.offline()
        {
            return;
        }
        let desired = self.client.desired_policy();
        if desired == self.client.published_policy() {
            return;
        }
        let client = self.client.clone();
        self.policy_sync = Some(tokio::spawn(async move {
            if let Err(error) = client.publish(desired).await {
                tracing::warn!(error = %format!("{error:#}"), "device policy publication failed");
                // Retry with the next change or poll, not in a tight loop.
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }));
    }
    async fn next<L: LocalEvents<B>>(&mut self, events: &mut L) -> Event<B::Peer, L::Event> {
        if !self.initialized {
            self.initialized = true;
            return Event::Change;
        }
        tokio::select! {
            event=events.next()=>Event::Local(event),
            _=self.desired.changed()=>Event::Change,
            Some(joined)=self.preparations.join_next(), if !self.preparations.is_empty()=>match joined {
                Ok((sid, result)) => Event::Prepared(sid, result),
                Err(error) => {
                    tracing::warn!(%error, "host preparation task ended abnormally");
                    Event::Poll
                }
            },
            Some((sid, candidate))=self.candidates.recv()=>Event::Candidate(sid, candidate),
            _=tokio::time::sleep(Duration::from_millis(250))=>Event::Poll,
        }
    }
    async fn apply<L: LocalEvents<B>>(
        &mut self,
        event: Event<B::Peer, L::Event>,
        signal: &mut SignalSession,
        events: &mut L,
    ) -> Result<()> {
        match event {
            Event::Local(event) => {
                let client = self.client.clone();
                events
                    .handle(event, client, self.end_all(signal, reason::HOST_CLOSED))
                    .await;
            }
            Event::Prepared(sid, result) => self.prepared(sid, result, signal).await?,
            Event::Change => self.change(signal).await?,
            Event::Candidate(sid, candidate) => {
                let Some(participant) = self.participants.get(&sid) else {
                    return Ok(());
                };
                let Some(peer) = participant.peer() else {
                    return Ok(());
                };
                let Some(candidate) = peer.local_candidate(candidate).await else {
                    return Ok(());
                };
                signal.send(participant.attempt.candidate(candidate))?;
            }
            Event::Poll => self.poll(signal).await?,
        }
        Ok(())
    }

    async fn change(&mut self, signal: &mut SignalSession) -> Result<()> {
        let started = std::time::Instant::now();
        let request = self.desired.borrow_and_update().clone();
        self.authorization = None;
        self.end_all(signal, self.client.end_reason()).await;
        if let Some(request) = request {
            let lease = self.client.lease(&request);
            if !lease.requested() {
                return Ok(());
            }
            lease.update(false, t().features.host_enabling);
            // Without a server, only direct connections reach this host.
            let offline = self.client.offline();
            let published = if offline {
                Ok(())
            } else {
                publish(&self.client, true, Duration::from_secs(10)).await
            };
            match published {
                Ok(()) if lease.requested() && self.client.is_active() => {
                    lease.update(
                        true,
                        if offline {
                            t().session.host_waiting_direct
                        } else {
                            t().features.host_waiting
                        },
                    );
                    self.authorization = Some(lease);
                    tracing::info!(
                        elapsed_ms = started.elapsed().as_millis(),
                        offline,
                        "host access enabled"
                    );
                }
                Ok(()) => {
                    if !offline {
                        let _ = publish(&self.client, false, WITHDRAW_WAIT).await;
                    }
                }
                Err(error)
                    if self.client.accepting_direct()
                        && crate::account::api::failure_code(&error)
                            .is_some_and(|code| code.retryable()) =>
                {
                    tracing::warn!(error = %format!("{error:#}"), "server unreachable; host access enabled for direct connections");
                    lease.update(true, t().session.host_direct_only);
                    self.authorization = Some(lease);
                    self.republish = true;
                }
                Err(error) => {
                    let _ = publish(&self.client, false, WITHDRAW_WAIT).await;
                    lease.update(false, t().session.host_service_unavailable);
                    lease.fail((t().session.host_enable_failed)(&format!("{error:#}")));
                }
            }
        } else {
            self.client.disabled(t().features.host_disabled.to_owned());
            if self.client.offline() {
                return Ok(());
            }
            if let Err(error) = publish(&self.client, false, WITHDRAW_WAIT).await {
                if !self.client.requested() {
                    self.client
                        .disabled((t().session.host_disabled_unpublished)(&format!(
                            "{error:#}"
                        )));
                }
            }
            tracing::info!(
                elapsed_ms = started.elapsed().as_millis(),
                "host access disabled"
            );
        }
        Ok(())
    }
    async fn prepared(
        &mut self,
        sid: String,
        result: Result<B::Peer>,
        signal: &mut SignalSession,
    ) -> Result<()> {
        let Some(participant) = self.participants.get_mut(&sid) else {
            // The participant left while its media was being prepared.
            if let Ok(prepared) = result {
                prepared.close().await;
            }
            return Ok(());
        };
        match result {
            Ok(mut prepared)
                if self.client.is_active()
                    && self.client.requested()
                    && !prepared.access_revoked() =>
            {
                // Candidates of every participant arrive on one channel.
                let mut candidates = prepared.take_candidates();
                let forward = self.candidate_tx.clone();
                let key = sid.clone();
                tokio::spawn(async move {
                    while let Some(candidate) = candidates.recv().await {
                        if forward.send((key.clone(), candidate)).is_err() {
                            break;
                        }
                    }
                });
                participant.stage = Stage::Connected(prepared);
                for envelope in participant.attempt.take_early() {
                    self.rtc(&sid, &envelope, signal).await?;
                }
            }
            Ok(prepared) => {
                prepared.close().await;
                self.remove(&sid, signal, Some(reason::REVOKED)).await;
            }
            Err(error) => {
                tracing::warn!(error=%format!("{error:#}"),"host connection preparation failed");
                participant
                    .granted
                    .fail((t().session.host_session_failed)(&format!("{error:#}")));
                // A local display/codec failure belongs to this incoming
                // connection; it must not tear down the presence connection.
                self.remove(&sid, signal, Some(reason::MEDIA_FAILED)).await;
            }
        }
        Ok(())
    }

    async fn poll(&mut self, signal: &mut SignalSession) -> Result<()> {
        self.sync_policy();
        if !self.client.requested() {
            self.end_all(signal, self.client.end_reason()).await;
            return Ok(());
        }
        let media_error = self.client.media_error();
        let sids: Vec<_> = self.participants.keys().cloned().collect();
        for sid in sids {
            let Some(participant) = self.participants.get_mut(&sid) else {
                continue;
            };
            // A trusted device removed by another process on this profile
            // (`Farwing trusted remove`) leaves as if removed here.
            if participant
                .attempt
                .trusted_key()
                .is_some_and(|key| self.client.no_longer_trusted(key))
            {
                self.remove(&sid, signal, Some(reason::KICKED)).await;
                continue;
            }
            let Some(peer) = participant.peer() else {
                continue;
            };
            if peer.access_revoked() {
                // Host access as a whole is still on (checked above): the
                // host user ended this participant.
                self.remove(&sid, signal, Some(reason::KICKED)).await;
                continue;
            }
            if peer.ended() {
                tracing::info!(error = ?media_error, "host cancelled media session retiring");
                // Source/encoding failure can invalidate verified values;
                // a normal remote close or network loss does not.
                if media_error.is_some() {
                    self.client.invalidate_media().await;
                }
                // A lost connection or a media failure is not a user kick:
                // the server frees the participant at once (instead of
                // after its resume window) and a controller that is still
                // there connects again.
                self.remove(&sid, signal, Some(reason::CONNECTION_LOST))
                    .await;
                continue;
            }
        }
        if self.participants.is_empty() {
            // Each participant releases the layout when its peer closes; the
            // last one restores it.
            self.displays = None;
        }
        Ok(())
    }

    async fn event(&mut self, envelope: &Envelope, signal: &mut SignalSession) -> Result<()> {
        if !self.client.is_active() {
            return Ok(());
        }
        if !self.client.requested() {
            refuse_incoming(signal, envelope).await;
            return Ok(());
        }
        let sid = envelope.sid.clone().unwrap_or_default();
        match envelope.kind.as_str() {
            types::SESSION_INCOMING => {
                if let Err(error) = self.incoming(envelope, signal) {
                    tracing::warn!(error = %format!("{error:#}"), "host incoming session refused");
                    if !sid.is_empty() {
                        let why = if error.chain().any(|cause| cause.is::<ParticipantLimit>()) {
                            reason::HOST_CLOSED
                        } else {
                            reason::MEDIA_FAILED
                        };
                        let _ = signal
                            .send_connected(
                                Envelope::new(
                                    types::SESSION_END,
                                    SessionEnd { reason: why.into() },
                                )
                                .with_sid(&sid),
                            )
                            .await;
                    }
                    return Err(error);
                }
            }
            types::RTC_OFFER | types::RTC_CANDIDATE => {
                let Some(participant) = self.participants.get_mut(&sid) else {
                    return Ok(());
                };
                if participant.peer().is_none() {
                    participant.attempt.defer_rtc(envelope)?;
                } else {
                    self.rtc(&sid, envelope, signal).await?;
                }
            }
            types::SESSION_BUDGET => {
                let Some(peer) = self.participants.get(&sid).and_then(|p| p.peer()) else {
                    return Ok(());
                };
                let budget: farwing_protocol::realtime::SessionBudget =
                    envelope.body().context("出口预算格式无效")?;
                peer.set_server_budget(budget.budget_kbps);
            }
            types::SESSION_RELAYS => {
                let Some(participant) = self.participants.get(&sid) else {
                    return Ok(());
                };
                let relays: SessionRelays = envelope.body().context("中转更新格式无效")?;
                let Some(peer) = participant.peer() else {
                    return Ok(());
                };
                let relay = relays.relay.allowed;
                peer.renew_relays(relays);
                tracing::info!(relay, "the session's relays renewed");
            }
            types::SESSION_PERMISSIONS => {
                let Some(participant) = self.participants.get(&sid) else {
                    return Ok(());
                };
                if let Some(grants) = participant.attempt.changed_grants(envelope)? {
                    participant.granted.set_grants(grants);
                    tracing::info!(grants = ?participant.granted.grants(), "participant capabilities changed");
                    // Without what the session is for (`view` for the
                    // desktop), it ends.
                    let required = participant.attempt.purpose.required_cap();
                    if !participant.granted.granted(required) {
                        tracing::info!(required, "participant lost the session's capability");
                        self.remove(&sid, signal, Some(reason::PERMISSION_REVOKED))
                            .await;
                    }
                }
            }
            types::SESSION_ENDED => {
                if self.participants.contains_key(&sid) {
                    let ended: SessionEnd = envelope.body().unwrap_or(SessionEnd {
                        reason: String::new(),
                    });
                    tracing::info!(reason = %ended.reason, "host matching session end received");
                    self.admissions.forget(&sid);
                    self.remove(&sid, signal, None).await;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn incoming(&mut self, envelope: &Envelope, signal: &SignalSession) -> Result<()> {
        let authorization = self.authorization.clone().context("本机被控尚未就绪")?;
        anyhow::ensure!(authorization.requested(), "本次被控许可已失效");
        tracing::info!("host received an authenticated incoming session");
        let incoming = self.admissions.incoming(
            envelope,
            |sid| self.participants.contains_key(sid),
            signal.router().map(Arc::as_ref),
            |id| self.client.take_admission(id),
            || self.client.client_identity(),
            self.client.is_guest(),
        )?;
        let session_id = incoming.attempt.session_id().to_owned();
        let authorization = if incoming.attempt.relation == Relation::Assist {
            authorization.for_assistance()
        } else {
            authorization
        };
        let grants = incoming.grants(
            || authorization.assist_grants(),
            |id, key| self.client.trusted_grants(id, key),
            || authorization.camera_allowed(),
        )?;
        let authorization = authorization.bind(grants, incoming.attempt.limit());
        let direct_ports = signal
            .router()
            .and_then(|router| router.session_ports(&session_id));
        tracing::info!(
            relation = ?incoming.attempt.relation,
            grants = ?authorization.grants(),
            participants = self.participants.len() + 1,
            direct = signal.is_direct(&session_id),
            "host participant capabilities"
        );
        incoming.attempt.check_local(
            || authorization.files_allowed(),
            || authorization.ports_allowed(),
        )?;
        let cancel = CancellationToken::new();
        let request = Preparation {
            direct: signal.is_direct(&session_id),
            forwarding: (direct_ports.is_none() && !incoming.options.data_only())
                .then_some(incoming.forward),
            cancel: cancel.clone(),
            incoming: &incoming,
        };
        let prepare = self
            .client
            .prepare(&authorization, request, &mut self.displays)?;
        let sid = session_id.clone();
        self.preparations
            .spawn(with_session_ports(direct_ports, async move {
                (sid, prepare.await)
            }));
        self.participants.insert(
            session_id,
            Participant {
                attempt: incoming.attempt,
                granted: authorization.clone(),
                stage: Stage::Preparing(cancel),
            },
        );
        authorization.update(true, t().session.host_preparing_screen);
        Ok(())
    }

    async fn rtc(
        &mut self,
        sid: &str,
        envelope: &Envelope,
        signal: &mut SignalSession,
    ) -> Result<()> {
        let Some(participant) = self.participants.get_mut(sid) else {
            return Ok(());
        };
        let Stage::Connected(peer) = &participant.stage else {
            anyhow::bail!("没有活动被控会话");
        };
        match participant.attempt.rtc(envelope)? {
            Some(RemoteRtc::IdentityMismatch(error)) => {
                tracing::warn!(error = %format!("{error:#}"), "controller SDP identity rejected");
                self.remove(sid, signal, Some(reason::IDENTITY_MISMATCH))
                    .await;
            }
            Some(RemoteRtc::Offer { offer, generation }) => {
                let answer = peer.answer(offer.sdp, offer.restart, offer.network).await?;
                signal.send(participant.attempt.answer(
                    answer,
                    offer.restart,
                    offer.network,
                    generation,
                )?)?;
            }
            Some(RemoteRtc::Candidate(candidate)) => {
                peer.add_candidate(candidate).await?;
            }
            None => {}
        }
        Ok(())
    }

    /// End one participant: tell the server (unless it ended the session
    /// itself) and close its peer.
    async fn remove(&mut self, sid: &str, signal: &mut SignalSession, why: Option<&str>) {
        let Some(participant) = self.participants.remove(sid) else {
            return;
        };
        if let Some(why) = why {
            // This host ends the session.
            self.admissions.forget(sid);
            Self::notify_termination(signal, sid, why).await;
        }
        let granted = participant.granted.clone();
        let id = participant.attempt.participant_id.clone();
        participant.stop().await;
        granted.update(true, t().features.host_waiting);
        tracing::info!(
            participant = %id,
            remaining = self.participants.len(),
            "host participant left"
        );
    }

    async fn end_all(&mut self, signal: &mut SignalSession, why: &str) {
        let sids: Vec<_> = self.participants.keys().cloned().collect();
        for sid in sids {
            self.remove(&sid, signal, Some(why)).await;
        }
        self.displays = None;
    }

    async fn notify_termination(signal: &mut SignalSession, sid: &str, why: &str) {
        // The end notice precedes local peer destruction and only ends this
        // participant's session; it is admitted by the current socket or dropped.
        let notice = Envelope::new(
            types::SESSION_END,
            SessionEnd {
                reason: why.to_owned(),
            },
        )
        .with_sid(sid);
        match signal.send_connected(notice).await {
            Ok(()) => tracing::info!(reason = why, "host session termination submitted"),
            Err(error) => {
                tracing::warn!(%error, "host termination notice unavailable; stopping locally without replay")
            }
        }
    }

    async fn close(mut self) {
        for (_, participant) in self.participants {
            participant.stop().await;
        }
        self.preparations.abort_all();
        while let Some(joined) = self.preparations.join_next().await {
            if let Ok((_, Ok(peer))) = joined {
                peer.close().await;
            }
        }
        self.displays = None;
        self.client.room_closed();
    }
}
