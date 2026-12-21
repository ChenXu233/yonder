//! Local participant ownership. The host keeps this registry and its authority
//! under the same lock. Each entry carries the backend's own media resources.
use super::{Authority, Control, Lease, Streams};
use crate::i18n::t;
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ConnectionInfo {
    #[serde(default)]
    pub session_id: String,
    pub device_id: String,
    pub client_id: String,
    pub elapsed_seconds: Option<u64>,
    pub observation_lost: bool,
    /// Remote assistance rather than an account or friend session.
    #[serde(default)]
    pub assistance: bool,
    /// The participant's key within this host (`participants`).
    #[serde(default)]
    pub participant: u64,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub device_name: String,
    /// `own`, `friend`, `assist` or `paired`.
    #[serde(default)]
    pub relation: String,
    /// The host owner withdrew `control` from this participant.
    #[serde(default)]
    pub control_blocked: bool,
    /// The participant's device key (empty when unknown).
    #[serde(default)]
    pub public_key: String,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct EndedConnection {
    pub id: String,
    pub connection: ConnectionInfo,
    pub assistance: bool,
    pub ended_at: i64,
}

impl EndedConnection {
    /// Only the process owning the session has a local connection clock.
    pub fn new(mut connection: ConnectionInfo, since: Instant, assistance: bool) -> Self {
        connection.elapsed_seconds = Some(since.elapsed().as_secs());
        connection.observation_lost = false;
        Self {
            id: uuid::Uuid::new_v4().simple().to_string(),
            connection,
            assistance,
            ended_at: chrono::Utc::now().timestamp(),
        }
    }
}

pub struct Participant<T> {
    pub connection: ConnectionInfo,
    pub control: Control,
    pub connected_since: Option<Instant>,
    pub connected: bool,
    pub local: T,
    streams: Streams,
}

impl<T> Participant<T> {
    /// The clock spans interruptions, including a reconnect on the same lease.
    pub fn set_connected(&mut self, connected: bool) {
        if connected && self.connected_since.is_none() {
            self.connected_since = Some(Instant::now());
        }
        self.connected = connected;
    }

    fn summary(&self) -> ConnectionInfo {
        let mut c = self.connection.clone();
        c.elapsed_seconds = self.connected_since.map(|at| at.elapsed().as_secs());
        c.control_blocked = self.control.blocked;
        c
    }
}

pub struct Registry<T> {
    entries: BTreeMap<u64, Participant<T>>,
    room_streams: Streams,
    visit_ended: bool,
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            room_streams: Streams::default(),
            visit_ended: false,
        }
    }
}

impl<T> Registry<T> {
    pub fn get(&self, key: &u64) -> Option<&Participant<T>> {
        self.entries.get(key)
    }

    pub fn get_mut(&mut self, key: &u64) -> Option<&mut Participant<T>> {
        self.entries.get_mut(key)
    }

    pub fn values(&self) -> impl Iterator<Item = &Participant<T>> {
        self.entries.values()
    }

    pub fn primary(&self) -> Option<&Participant<T>> {
        self.entries.first_key_value().map(|(_, p)| p)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn connections(&self) -> Vec<ConnectionInfo> {
        self.values().map(Participant::summary).collect()
    }

    /// The caller checks application cancellation while holding the same lock.
    pub fn admit(
        &mut self,
        authority: &mut Authority,
        source: Lease,
        assistance: bool,
        local: T,
    ) -> Result<Lease> {
        ensure!(
            self.current(authority, source),
            "{}",
            t().features.peer_lease_expired
        );
        let (key, lease) = authority.admit(self.entries.len())?;
        if self.entries.is_empty() {
            self.room_streams.clear();
        }
        self.entries.insert(
            key,
            Participant {
                connection: ConnectionInfo {
                    session_id: uuid::Uuid::new_v4().simple().to_string(),
                    assistance,
                    participant: key,
                    ..Default::default()
                },
                connected_since: None,
                connected: false,
                control: Control::default(),
                streams: Streams::default(),
                local,
            },
        );
        Ok(lease)
    }

    pub fn current(&self, authority: &Authority, lease: Lease) -> bool {
        let streams = match lease.participant {
            Some(key) => self.get(&key).map(|p| &p.streams),
            None => Some(&self.room_streams),
        };
        lease.current(authority, streams)
    }

    pub fn primary_lease(&self, lease: Lease) -> bool {
        lease
            .participant
            .is_none_or(|key| self.entries.keys().next() == Some(&key))
    }

    /// Access to generations after checking ownership of the participant and track.
    pub fn streams_mut(&mut self, lease: Lease) -> Option<&mut Streams> {
        match lease.participant {
            Some(key) => self.get_mut(&key).map(|p| &mut p.streams),
            None => Some(&mut self.room_streams),
        }
    }

    fn key_for_session(&self, session: &str) -> Option<u64> {
        self.entries
            .iter()
            .find_map(|(&key, p)| (p.connection.session_id == session).then_some(key))
    }

    /// The participant keeps watching. A block takes precedence over temporary control.
    pub fn block_control(&mut self, session: &str, blocked: bool) -> bool {
        let Some(p) = self
            .key_for_session(session)
            .and_then(|key| self.get_mut(&key))
        else {
            return false;
        };
        if p.control.blocked != blocked {
            p.control.blocked = blocked;
            tracing::info!(
                participant = p.connection.participant,
                blocked,
                "host owner changed the control permission of a participant"
            );
        }
        true
    }

    pub fn disconnect(&mut self, session: &str) -> Option<Participant<T>> {
        let key = self.key_for_session(session)?;
        self.remove(key)
    }

    pub fn remove(&mut self, key: u64) -> Option<Participant<T>> {
        let p = self.entries.remove(&key)?;
        if p.connection.assistance
            && p.connected_since.is_some()
            && !self.values().any(|other| other.connection.assistance)
        {
            self.visit_ended = true;
        }
        Some(p)
    }

    pub fn take_visit_ended(&mut self) -> bool {
        std::mem::take(&mut self.visit_ended)
    }

    /// Room teardown does not generate individual visitor departure events.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.room_streams.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::host::access::{Grants, ParticipantLimit};
    use farwing_protocol::caps;

    #[test]
    fn disconnect_revokes_one_participant_and_returns_its_slot() -> Result<()> {
        let mut authority = Authority::default();
        authority.set_allowed(true);
        authority.max_participants = 2;
        let source = authority.request().unwrap().lease();
        let mut peers = Registry::default();
        let first = peers.admit(&mut authority, source, false, "first")?;
        let second = peers.admit(&mut authority, source, false, "second")?;
        let a = first.begin_stream(peers.streams_mut(first).unwrap(), 1);
        let b = second.begin_stream(peers.streams_mut(second).unwrap(), 1);
        assert!(peers.primary_lease(first));
        let sid = peers.primary().unwrap().connection.session_id.clone();
        assert!(
            peers
                .admit(&mut authority, source, false, "next")
                .err()
                .unwrap()
                .is::<ParticipantLimit>()
        );
        assert_eq!(peers.disconnect(&sid).unwrap().local, "first");
        assert!(peers.disconnect(&sid).is_none());
        assert!(!peers.current(&authority, a));
        assert!(peers.current(&authority, b));
        assert!(peers.primary_lease(second));
        let next = peers.admit(&mut authority, source, false, "next")?;
        assert_ne!(first.participant, next.participant);
        authority.set_allowed(false);
        peers.clear();
        authority.set_allowed(true);
        assert!(peers.admit(&mut authority, source, false, "old").is_err());
        assert!(!peers.current(&authority, b));
        let fresh = authority.request().unwrap().lease();
        assert!(peers.admit(&mut authority, fresh, false, "new").is_ok());
        Ok(())
    }

    #[test]
    fn blocking_one_session_does_not_end_viewing_or_change_the_others() -> Result<()> {
        let mut authority = Authority::default();
        authority.set_allowed(true);
        authority.max_participants = 2;
        let source = authority.request().unwrap().lease();
        let mut peers = Registry::default();
        let first = peers.admit(&mut authority, source, false, ())?;
        let second = peers.admit(&mut authority, source, false, ())?;
        let mut grants = Grants::default();
        grants.bind(&[caps::VIEW.into(), caps::DISPLAY.into()]);
        let p = peers.get_mut(&first.participant.unwrap()).unwrap();
        p.control.temporary = true;
        p.connection.session_id = "a".into();
        assert!(grants.display(|| p.control));
        assert!(peers.block_control("a", true));
        assert!(!grants.display(|| peers.primary().unwrap().control));
        assert!(peers.current(&authority, first));
        assert!(peers.current(&authority, second));
        let views = peers.connections();
        assert!(views[0].control_blocked && !views[1].control_blocked);
        assert!(peers.block_control("a", false));
        assert!(grants.display(|| peers.primary().unwrap().control));
        assert!(!peers.block_control("absent", true));
        Ok(())
    }

    #[test]
    fn only_the_last_connected_assistant_ends_the_visit() -> Result<()> {
        let mut host = Authority::default();
        host.set_allowed(true);
        host.max_participants = 3;
        let source = host.request().unwrap().lease();
        let mut peers = Registry::default();
        let account = peers.admit(&mut host, source, false, ())?;
        let failed = peers.admit(&mut host, source, true, ())?;
        peers.remove(failed.participant.unwrap());
        assert!(!peers.take_visit_ended());
        let a = peers
            .admit(&mut host, source, true, ())?
            .participant
            .unwrap();
        let b = peers
            .admit(&mut host, source, true, ())?
            .participant
            .unwrap();
        peers.get_mut(&a).unwrap().set_connected(true);
        let peer = peers.get_mut(&b).unwrap();
        peer.set_connected(true);
        let start = peer.connected_since.unwrap();
        peer.set_connected(false);
        peer.set_connected(true);
        assert_eq!(peer.connected_since, Some(start));
        peers.remove(a);
        assert!(!peers.take_visit_ended());
        peers.remove(b);
        assert!(peers.take_visit_ended());
        assert!(!peers.take_visit_ended());
        assert!(peers.current(&host, account));
        Ok(())
    }
}
