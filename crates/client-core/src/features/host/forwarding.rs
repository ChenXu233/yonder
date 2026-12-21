//! Multi-viewer forwarding on the host (`docs/protocol/deployment-design.md`
//! §5.4): when the server forwards and enough participants watch, the host
//! sends its picture once to the server's forwarder and the participants
//! receive it from there. Their own video tracks stop sending (their encoder
//! groups go on, for the uplink); audio, input and every other channel stay
//! on each participant's connection. A participant that cannot receive
//! through the forwarder gets its picture directly again.

pub mod forward;
#[cfg(test)]
mod tests;
mod uplink;

use crate::features::stream_control::wire::{ForwardStatus, ForwardedTrack, MediaForward};
use crate::media::frame_crypto::{Encryptor, FrameKey};
use crate::media::publish::encode_group::Registry;
use crate::transport::nat::NetworkProfile;
use farwing_protocol::api::{Forwarding, RoomCreated};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
pub use uplink::{AudioFeed, ConfigureAudio, StartAudio};
use uplink::{Cipher, Uplink};
use webrtc::ice_transport::ice_server::RTCIceServer;

pub use farwing_protocol::api::ForwardMode as Mode;

/// Account-bound requests, active encoder registry and optional host sound.
/// The same network profile and sender timing apply to direct and forwarded video.
pub trait Backend: Clone + Send + Sync + 'static {
    fn forwarding(&self) -> impl Future<Output = anyhow::Result<Option<Forwarding>>> + Send;
    fn sfu_create_room(
        &self,
        sessions: Vec<String>,
        mode: Mode,
        offer: String,
    ) -> impl Future<Output = anyhow::Result<RoomCreated>> + Send;
    fn sfu_update_room(
        &self,
        room: String,
        sessions: Vec<String>,
    ) -> impl Future<Output = anyhow::Result<()>> + Send;
    fn sfu_close_room(&self, room: String) -> impl Future<Output = anyhow::Result<()>> + Send;
    fn network(&self) -> &NetworkProfile;
    fn encoders(&self) -> Arc<Registry>;
    fn send_config(&self) -> farwing_net::send::Config;
    fn audio(&self) -> Option<StartAudio>;
}
/// How often participants and encoder groups are looked at.
const TICK: Duration = Duration::from_millis(250);
/// The server's forwarding settings are read again after this.
const FEATURES_TTL: Duration = Duration::from_secs(60);
/// After a room could not be opened, the next try waits this long.
const RETRY: Duration = Duration::from_secs(30);
/// A participant that could not receive through the forwarder gets its
/// picture directly for this long.
const EXCLUDED: Duration = Duration::from_secs(300);
/// A closed room still forwards this long, until the participants show
/// their own picture again.
const CLOSE_GRACE: Duration = Duration::from_secs(3);
/// A new frame key is used this long after the participants got it.
const KEY_SWITCH: Duration = Duration::from_secs(2);

/// A participant's part in forwarding, read by its capture workers and its
/// sound.
#[derive(Default)]
pub struct Flags {
    /// In a room: the uplink carries this participant's stream.
    pub in_room: AtomicBool,
    /// The participant shows the forwarder's picture: its own media stops.
    /// Until then it keeps it, so switching costs the picture nothing.
    pub receiving: AtomicBool,
    /// The forwarder gives the participant the low layer (§5.5).
    pub low: AtomicBool,
    /// The server's egress budget for this participant while relayed
    /// (kbit/s; 0: none; `docs/protocol/egress-policy.md` §4.2).
    pub server_budget_kbps: std::sync::atomic::AtomicU32,
}

struct Entry {
    session_id: String,
    forwarded: Arc<Flags>,
    /// A native controller watching the desktop.
    eligible: bool,
    /// The server lets the participant receive through a forwarder
    /// (`docs/protocol/egress-policy.md` §3.3).
    allowed: bool,
    /// The participant takes forwarded media only end-to-end encrypted.
    e2ee_only: bool,
    excluded_until: Option<Instant>,
    instruction: watch::Sender<Option<MediaForward>>,
    /// Whether the participant may hear the host.
    audio: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The participant's video feedback: that of the forwarder's tracks
    /// reaches its own tracks' recovery.
    recovery: Arc<crate::media::publish::recovery::Inbox>,
    /// The room, tracks, frame key and audio track last told.
    told: Option<(String, Vec<(u32, String)>, u8, String)>,
    /// The generation of the last instruction; answers to older ones are
    /// stale.
    generation: u32,
    /// The last generation the participant receives through the forwarder.
    confirmed: u32,
}

impl Entry {
    /// A participant for a room in `mode`.
    fn candidate(&self, now: Instant, mode: Mode) -> bool {
        self.eligible
            && self.allowed
            && !(self.e2ee_only && mode == Mode::Compatible)
            && self.excluded_until.is_none_or(|until| now >= until)
    }
}

/// End-to-end mode: the frame key participants get, and the uplink's cipher.
struct Keys {
    id: u8,
    material: [u8; crate::media::frame_crypto::KEY_BYTES],
    cipher: Cipher,
    /// The uplink still encrypts with the previous key until then.
    switch_at: Option<Instant>,
}

impl Keys {
    fn new() -> anyhow::Result<Self> {
        let material = FrameKey::generate();
        Ok(Self {
            id: 1,
            material,
            cipher: Arc::new(Mutex::new(Encryptor::new(FrameKey::new(1, &material)?))),
            switch_at: None,
        })
    }

    /// A new key for the participants (one left); the uplink takes it once
    /// they have had time to receive it.
    fn rotate(&mut self) {
        self.id = self.id.wrapping_add(1).max(1);
        self.material = FrameKey::generate();
        self.switch_at = Some(Instant::now() + KEY_SWITCH);
    }

    fn switch_due(&mut self) {
        if self.switch_at.is_some_and(|at| Instant::now() >= at) {
            self.switch_at = None;
            if let Ok(key) = FrameKey::new(self.id, &self.material) {
                self.cipher
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .set_key(key);
                tracing::info!(key = self.id, "forwarded frames use the new key");
            }
        }
    }
}

struct Room {
    id: String,
    mode: Mode,
    keys: Option<Keys>,
    uplink: Arc<Uplink>,
    sessions: BTreeSet<String>,
}

struct State<B> {
    entries: BTreeMap<u64, Entry>,
    client: Option<B>,
    ice: Vec<RTCIceServer>,
    features: Option<(Option<Forwarding>, Instant)>,
    room: Option<Room>,
    retry_at: Option<Instant>,
    generation: u32,
    running: bool,
}

/// The server session and the host that owns its forwarding rights.
pub struct Subscription<B> {
    pub client: B,
    pub session_id: String,
    pub allowed: bool,
    pub e2ee_only: bool,
}

/// A participant's place in forwarding; leaves on drop.
pub struct Registration<B> {
    rooms: Arc<Rooms<B>>,
    key: u64,
    instruction: watch::Receiver<Option<MediaForward>>,
}

/// One forwarding room for all participants of a host.
pub struct Rooms<B> {
    mode: AtomicBool,
    state: Mutex<State<B>>,
    wake: Arc<Notify>,
}

impl<B> Rooms<B> {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            mode: AtomicBool::new(false),
            state: Mutex::new(State {
                entries: BTreeMap::new(),
                client: None,
                ice: Vec::new(),
                features: None,
                room: None,
                retry_at: None,
                generation: 0,
                running: false,
            }),
            wake: Arc::new(Notify::new()),
        })
    }
    fn state(&self) -> MutexGuard<'_, State<B>> {
        super::lock(&self.state)
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn set_mode(&self, mode: Mode) {
        self.mode.store(mode == Mode::Compatible, Ordering::Release);
    }
    fn mode(&self, server: &Forwarding, e2ee_only: bool) -> Option<Mode> {
        let preferred = if !e2ee_only && self.mode.load(Ordering::Acquire) {
            Mode::Compatible
        } else {
            Mode::E2ee
        };
        if server.modes.contains(&preferred) {
            Some(preferred)
        } else if e2ee_only {
            None
        } else {
            server.modes.first().copied()
        }
    }

    /// The uplink refused a repair on its track `ssrc`: the participants who
    /// receive it lost the frame as well.
    fn repair_refused(&self, ssrc: u32) {
        for entry in self.state().entries.values() {
            entry.recovery.refused(ssrc);
        }
    }

    /// Participant `key` watches the picture again (a candidate for the room),
    /// or only listens (audio only: not in the room, nothing forwarded to it).
    pub fn set_eligible(&self, key: u64, eligible: bool) {
        let mut state = self.state();
        let Some(entry) = state.entries.get_mut(&key) else {
            return;
        };
        if entry.eligible == eligible {
            return;
        }
        entry.eligible = eligible;
        drop(state);
        self.wake();
    }

    /// The server lets participant `key` receive through a forwarder, or no
    /// longer (it goes back to receiving directly).
    pub fn set_allowed(&self, key: u64, allowed: bool) {
        let mut state = self.state();
        let Some(entry) = state.entries.get_mut(&key) else {
            return;
        };
        if entry.allowed == allowed {
            return;
        }
        entry.allowed = allowed;
        drop(state);
        tracing::info!(
            participant = key,
            allowed,
            "forwarding allowed for the participant changed"
        );
        self.wake();
    }
}
impl<B: Backend> Rooms<B> {
    /// Registers participant `key` of the server session; `forwarded`
    /// are the flags its tracks read.
    pub fn register(
        self: &Arc<Self>,
        key: u64,
        subscription: Subscription<B>,
        forwarded: Arc<Flags>,
        eligible: bool,
        ice: Vec<RTCIceServer>,
        audio: Arc<dyn Fn() -> bool + Send + Sync>,
        recovery: Arc<crate::media::publish::recovery::Inbox>,
    ) -> Registration<B> {
        let (instruction, receiver) = watch::channel(None);
        let mut state = self.state();
        let Subscription {
            client,
            session_id,
            allowed,
            e2ee_only,
        } = subscription;
        if state.entries.is_empty() || state.ice.is_empty() {
            state.ice = ice;
        }
        state.client = Some(client);
        state.entries.insert(
            key,
            Entry {
                session_id,
                forwarded,
                eligible,
                allowed,
                e2ee_only,
                excluded_until: None,
                instruction,
                audio,
                recovery,
                told: None,
                generation: 0,
                confirmed: 0,
            },
        );
        if !state.running {
            state.running = true;
            tokio::spawn(self.clone().run());
        }
        drop(state);
        self.wake();
        Registration {
            rooms: self.clone(),
            key,
            instruction: receiver,
        }
    }
}
impl<B> Registration<B> {
    /// What to tell the participant; `None` until there is something.
    pub fn instructions(&self) -> watch::Receiver<Option<MediaForward>> {
        self.instruction.clone()
    }

    /// The participant's answer to an instruction.
    pub fn status(&self, status: &ForwardStatus) {
        let mut state = self.rooms.state();
        let mut generation = state.generation;
        let Some(entry) = state.entries.get_mut(&self.key) else {
            return;
        };
        if status.generation != entry.generation {
            tracing::debug!(
                participant = self.key,
                generation = status.generation,
                "stale forwarding status"
            );
            return;
        }
        if status.receiving {
            tracing::info!(
                participant = self.key,
                generation = status.generation,
                "participant receives through the forwarder"
            );
            if entry
                .told
                .as_ref()
                .is_some_and(|(room, ..)| !room.is_empty())
            {
                entry.forwarded.receiving.store(true, Ordering::Release);
            }
            entry.confirmed = status.generation;
            // Back on the main stream: the participant leaves the low layer.
            drop(state);
            self.rooms.wake();
            return;
        }
        tracing::warn!(participant = self.key, error = %status.error,
            "participant cannot receive through the forwarder; sending directly");
        entry.excluded_until = Some(Instant::now() + EXCLUDED);
        direct(entry, &mut generation);
        state.generation = generation;
        drop(state);
        self.rooms.wake();
    }
}

impl<B> Drop for Registration<B> {
    fn drop(&mut self) {
        self.rooms.state().entries.remove(&self.key);
        self.rooms.wake();
    }
}

/// Back to direct media for `entry`; telling it takes the next generation.
fn direct(entry: &mut Entry, generation: &mut u32) {
    entry.forwarded.receiving.store(false, Ordering::Release);
    entry.forwarded.in_room.store(false, Ordering::Release);
    entry.forwarded.low.store(false, Ordering::Release);
    if entry.told.take().is_some() {
        entry.recovery.forward(&[]);
        *generation = generation.wrapping_add(1);
        let generation = *generation;
        entry.generation = generation;
        entry.instruction.send_replace(Some(MediaForward {
            generation,
            session: entry.session_id.clone(),
            ..Default::default()
        }));
    }
}

impl<B: Backend> Rooms<B> {
    async fn run(self: Arc<Self>) {
        loop {
            tokio::select! {
                _ = self.wake.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            if !self.step().await {
                break;
            }
        }
    }

    /// One look at the participants; `false` once there is nothing left to do.
    async fn step(self: &Arc<Self>) -> bool {
        let now = Instant::now();
        let (client, features_due) = {
            let mut state = self.state();
            if state.entries.is_empty() && state.room.is_none() {
                state.running = false;
                state.client = None;
                state.ice.clear();
                state.features = None;
                state.retry_at = None;
                return false;
            }
            let due = state
                .features
                .as_ref()
                .is_none_or(|(_, at)| at.elapsed() >= FEATURES_TTL);
            (state.client.clone(), due)
        };
        let Some(client) = client else { return true };
        if features_due {
            let forwarding = client.forwarding().await.ok().flatten();
            self.state().features = Some((forwarding, Instant::now()));
        }

        let forwarding = self.state().features.as_ref().and_then(|(f, _)| f.clone());
        // The owner's mode when the server allows it, else the server's; none
        // when this host takes end-to-end only and the server does not offer it.
        let e2ee_only = client.network().current().e2ee_only;
        let mode = forwarding.as_ref().and_then(|f| self.mode(f, e2ee_only));
        let (candidates, room) = {
            let state = self.state();
            let candidates: BTreeMap<u64, String> = state
                .entries
                .iter()
                .filter(|(_, e)| mode.is_some_and(|mode| e.candidate(now, mode)))
                .map(|(key, e)| (*key, e.session_id.clone()))
                .collect();
            (
                candidates,
                state.room.as_ref().map(|r| (r.id.clone(), r.mode)),
            )
        };
        let wanted = forwarding
            .as_ref()
            .is_some_and(|f| candidates.len() >= f.threshold as usize);

        let failed = self
            .state()
            .room
            .as_ref()
            .is_some_and(|r| r.uplink.failed());
        // A room in a mode no longer chosen closes; the next one opens in it.
        let stale = room
            .as_ref()
            .is_some_and(|(_, current)| Some(*current) != mode);
        if room.is_some() && (!wanted || failed || stale) {
            self.close(&client, failed).await;
            return true;
        }
        if room.is_none() {
            if let Some(mode) = mode.filter(|_| wanted)
                && self.state().retry_at.is_none_or(|at| now >= at)
            {
                self.open(&client, mode, &candidates).await;
            }
            return true;
        }

        // The room's sessions follow the candidates.
        let sessions: BTreeSet<String> = candidates.values().cloned().collect();
        let (room_id, changed) = {
            let state = self.state();
            let room = state.room.as_ref().expect("room");
            (room.id.clone(), room.sessions != sessions)
        };
        if changed {
            match client
                .sfu_update_room(room_id.clone(), sessions.iter().cloned().collect())
                .await
            {
                Ok(()) => {
                    if let Some(room) = self.state().room.as_mut() {
                        // Someone left: the frames get a key they do not have.
                        if !room.sessions.is_subset(&sessions)
                            && let Some(keys) = room.keys.as_mut()
                        {
                            keys.rotate();
                        }
                        room.sessions = sessions.clone();
                    }
                }
                Err(error) => tracing::warn!(%error, "forwarding room sessions not updated"),
            }
        }
        let mut state = self.state();
        let Some(room) = state.room.as_mut() else {
            return true;
        };
        if let Some(keys) = room.keys.as_mut() {
            keys.switch_due();
        }
        let (room_id, mode, uplink) = (room.id.clone(), room.mode, room.uplink.clone());
        let frame_key = room.keys.as_ref().map(|k| (k.id, k.material.to_vec()));
        let room_sessions = room.sessions.clone();
        let mapping = uplink.reconcile(self);
        let mut generation = state.generation;
        for (key, entry) in state.entries.iter_mut() {
            if !entry.candidate(now, mode) || !room_sessions.contains(&entry.session_id) {
                direct(entry, &mut generation);
                continue;
            }
            entry.forwarded.in_room.store(true, Ordering::Release);
            let mut tracks: Vec<(u32, String)> = mapping
                .iter()
                .filter(|((participant, _), _)| participant == key)
                .map(|((_, index), track)| (*index as u32, track.clone()))
                .collect();
            let mut low = uplink.low(&entry.session_id);
            // Back to the main stream: the participant is told the main
            // stream's tracks at once but stays in the low layer's group (which
            // ends with its last member) until its viewer receives them (先接后断).
            if !low && !tracks.is_empty() {
                let main: Option<Vec<(u32, String)>> = tracks
                    .iter()
                    .map(|(index, track)| uplink.main_track(track).map(|main| (*index, main)))
                    .collect();
                if let Some(main) = main {
                    low = entry.confirmed != entry.generation
                        || entry
                            .told
                            .as_ref()
                            .is_none_or(|(_, told, ..)| *told != main);
                    tracks = main;
                }
            }
            entry.forwarded.low.store(low, Ordering::Release);
            if tracks.is_empty() {
                continue;
            }
            let key_id = frame_key.as_ref().map_or(0, |(id, _)| *id);
            let audio = if uplink.has_audio() && (entry.audio)() {
                uplink::AUDIO_TRACK.to_owned()
            } else {
                String::new()
            };
            let told = Some((room_id.clone(), tracks.clone(), key_id, audio.clone()));
            if entry.told != told {
                let forwarded: Vec<(u32, usize)> = tracks
                    .iter()
                    .filter_map(|(index, track)| {
                        uplink.ssrc(track).map(|ssrc| (ssrc, *index as usize))
                    })
                    .collect();
                entry.recovery.forward(&forwarded);
                generation = generation.wrapping_add(1);
                entry.told = told;
                entry.generation = generation;
                entry.instruction.send_replace(Some(MediaForward {
                    generation,
                    room: room_id.clone(),
                    mode: mode_name(mode).to_owned(),
                    tracks: tracks
                        .into_iter()
                        .map(|(index, track)| ForwardedTrack { index, track })
                        .collect(),
                    session: entry.session_id.clone(),
                    key: frame_key
                        .as_ref()
                        .map(|(_, k)| k.clone())
                        .unwrap_or_default(),
                    key_id: u32::from(key_id),
                    audio,
                }));
            }
        }
        state.generation = generation;
        true
    }

    async fn open(&self, client: &B, mode: Mode, candidates: &BTreeMap<u64, String>) {
        let ice = self.state().ice.clone();
        let sessions: Vec<String> = candidates.values().cloned().collect();
        let result: anyhow::Result<_> = async {
            let keys = (mode == Mode::E2ee).then(Keys::new).transpose()?;
            let cipher = keys.as_ref().map(|k| k.cipher.clone());
            let (uplink, offer) = Uplink::new(client, ice, cipher, self.wake.clone()).await?;
            let uplink = Arc::new(uplink);
            match client.sfu_create_room(sessions.clone(), mode, offer).await {
                Ok(created) => {
                    uplink.answer(created.answer).await?;
                    tracing::info!(
                        room = %created.room,
                        node = ?created.node,
                        participants = sessions.len(),
                        mode = mode_name(mode),
                        "forwarding room opened"
                    );
                    Ok((created.room, uplink, keys))
                }
                Err(error) => {
                    uplink.close().await;
                    Err(error)
                }
            }
        }
        .await;
        let mut state = self.state();
        match result {
            Ok((id, uplink, keys)) => {
                state.retry_at = None;
                state.room = Some(Room {
                    id,
                    mode,
                    keys,
                    uplink,
                    sessions: sessions.into_iter().collect(),
                });
            }
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "forwarding room not opened; sending directly");
                state.retry_at = Some(Instant::now() + RETRY);
            }
        }
        drop(state);
        self.wake();
    }

    async fn close(&self, client: &B, failed: bool) {
        let room = {
            let mut state = self.state();
            let room = state.room.take();
            let mut generation = state.generation;
            for entry in state.entries.values_mut() {
                direct(entry, &mut generation);
            }
            state.generation = generation;
            if failed {
                state.retry_at = Some(Instant::now() + RETRY);
            }
            room
        };
        let Some(room) = room else { return };
        tracing::info!(room = %room.id, failed, "forwarding room closed; sending directly");
        // The participants show the forwarder's picture until their own
        // arrives: the room forwards a little longer.
        let client = client.clone();
        let finish = async move {
            if !failed {
                tokio::time::sleep(CLOSE_GRACE).await;
            }
            room.uplink.close().await;
            if let Err(error) = client.sfu_close_room(room.id).await {
                tracing::debug!(%error, "forwarding room not closed on the server");
            }
        };
        tokio::spawn(finish);
    }
}
fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::E2ee => "e2ee",
        Mode::Compatible => "compatible",
    }
}
