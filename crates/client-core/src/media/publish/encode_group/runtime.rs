//! Shared encoders (`docs/protocol/v2-design.md` §4.2): every stream is one
//! encoder [pipeline](crate::media::publish::pipeline), and participants that watch the
//! same screen with the same parameters are members of one.
//!
//! The pipeline thread captures, encodes and hands every frame to each
//! member on that member's own RTP clock. Members keep their transports,
//! packetizers and clocks; they vote their allowance, ask for keyframes and
//! report their viewers' references. The pipeline encodes at the minimum of
//! the active votes and lives while it has members.
//!
//! Multi-viewer forwarding (`docs/protocol/deployment-design.md` §5.4): a
//! participant whose picture goes through the server's forwarder is marked
//! forwarded and takes no frames itself; the uplink to the forwarder joins
//! the group as an observer. Observers alone do not keep a pipeline.
use super::{Choice, End, Key, Output, Vote, aggregate, choose, rebase};
use crate::media::capture::Snapshot;
use crate::media::encoding::Encoded;
use crate::media::publish::{parameters::MIN_ENCODER_RATE, pipeline::Start, recovery};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Soft process limit. An incompatible source still needs its own encoder.
pub const MAX_ENCODERS: usize = 4;

/// A member waiting for a keyframe asks again after this long.
const KEYFRAME_RETRY: Duration = Duration::from_secs(1);

struct Member {
    /// The forwarder uplink: takes frames, does not keep the pipeline.
    observer: bool,
    /// Its viewer presents AV1 at the declared visible size (the padding of
    /// an aligned-only encoder left out).
    av1_visible_size: bool,
    /// While this member's picture goes through the forwarder: its
    /// participant and track.
    forwarded: Option<(u64, usize)>,
    vote: Option<Vote>,
    keyframe: bool,
    /// Where this member's frames go, on its own clock.
    frames: mpsc::Sender<Encoded>,
    clock: Instant,
    /// Decoding must (re)start at a keyframe: it joined, fell behind or did
    /// not take frames.
    awaiting: bool,
    /// When the pipeline last made a keyframe for this member's wait.
    asked: Option<Instant>,
    /// Since when its queue has been full while others took frames.
    blocked: Option<Instant>,
    /// Bytes and frames delivered, and when the last one was.
    bytes: u64,
    last: Option<Instant>,
    /// Long-term references this member's viewer holds, and when it said so.
    held: Option<(recovery::Held, Instant)>,
    /// An unanswered recovery request of this member's viewer.
    recovery: Option<recovery::Request>,
    rtt: Option<Duration>,
}

impl Member {
    fn new(
        frames: mpsc::Sender<Encoded>,
        clock: Instant,
        observer: bool,
        av1_visible_size: bool,
    ) -> Self {
        Self {
            observer,
            av1_visible_size,
            forwarded: None,
            vote: None,
            keyframe: false,
            frames,
            clock,
            awaiting: true,
            asked: None,
            blocked: None,
            bytes: 0,
            last: None,
            held: None,
            recovery: None,
            rtt: None,
        }
    }
    /// Takes frames now.
    fn active(&self) -> bool {
        self.vote.is_some_and(|vote| vote.peak >= MIN_ENCODER_RATE)
    }

    fn retry_due(&self, now: Instant) -> bool {
        self.active()
            && self.awaiting
            && self
                .asked
                .is_none_or(|at| now.saturating_duration_since(at) >= KEYFRAME_RETRY)
    }
}

struct Inner {
    /// Approximate output size, for the closest-group choice.
    size: (u32, u32),
    /// By member number, i.e. by joining order.
    members: BTreeMap<u64, Member>,
    output_revision: u64,
    output: Option<(u64, Output)>,
    cursor: Option<Snapshot>,
    end: Option<End>,
}

pub struct Group {
    /// What it encodes; a member alone retunes it ([`Registry::retune`]).
    key: Mutex<Key>,
    /// Unique per process, for the uplink's track assignment.
    serial: u64,
    /// The pipeline stops: no member is left.
    stopped: Arc<AtomicBool>,
    inner: Mutex<Inner>,
}

impl Group {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn key(&self) -> Key {
        self.key.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    // ------------------------------------------------- the pipeline's side

    /// Set once the last member left; also aborts a blocked encode.
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stopped.clone()
    }
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    /// The pipeline ended; its members leave and try again.
    pub fn end(&self, end: End) {
        self.lock().end = Some(end);
    }
    /// The allowance over the active members; `None` while nobody takes
    /// frames.
    pub fn aggregate(&self) -> Option<Vote> {
        aggregate(
            self.lock().members.values().filter_map(|m| m.vote),
            MIN_ENCODER_RATE,
        )
    }
    /// A busy transfer must not consume the request just to choose a capture timeout.
    pub(crate) fn keyframe_due(&self, now: Instant) -> bool {
        self.lock()
            .members
            .values()
            .any(|m| m.keyframe || m.retry_due(now))
    }
    /// Whether a keyframe is due: a member asked, or one waits to start.
    pub fn take_keyframe(&self, now: Instant) -> bool {
        let mut inner = self.lock();
        let mut wanted = false;
        for member in inner.members.values_mut() {
            wanted |= std::mem::take(&mut member.keyframe);
            if member.retry_due(now) {
                member.asked = Some(now);
                wanted = true;
            }
        }
        wanted
    }
    /// Every member's recent acknowledgement (at most 2 s old: a member
    /// that stops acknowledging does not hold the others back), the
    /// unanswered recovery requests and the longest round trip.
    pub fn take_feedback(
        &self,
    ) -> (
        Vec<recovery::Held>,
        Vec<recovery::Request>,
        Option<Duration>,
    ) {
        let mut inner = self.lock();
        let mut held = Vec::new();
        let mut requests = Vec::new();
        let mut rtt = None::<Duration>;
        for member in inner.members.values_mut() {
            if let Some((h, at)) = &member.held
                && at.elapsed() <= Duration::from_secs(2)
            {
                held.push(h.clone());
            }
            requests.extend(member.recovery.take());
            rtt = rtt.max(member.rtt);
        }
        (held, requests, rtt)
    }
    /// Whether more than one member watches (references must suit all).
    pub fn shared(&self) -> bool {
        self.lock().members.len() > 1
    }
    /// Whether to wait before the next frame: an active member's queue is
    /// full. A member alone holds the pipeline back as long as it needs;
    /// among several, one that stays full for `patience` is left behind
    /// (it restarts at a keyframe).
    pub fn backpressure(&self, now: Instant, patience: Duration) -> bool {
        let mut inner = self.lock();
        let active = inner.members.values().filter(|m| m.active()).count();
        let mut wait = false;
        for member in inner.members.values_mut() {
            let full = member.active() && !member.awaiting && member.frames.capacity() == 0;
            if !full {
                member.blocked = None;
                continue;
            }
            let since = *member.blocked.get_or_insert(now);
            wait |= active == 1 || now.saturating_duration_since(since) < patience;
        }
        wait
    }
    /// Hand one encoded frame (on the pipeline clock `clock`) to every
    /// member that takes frames and is not waiting for a keyframe.
    pub fn publish(&self, frame: &Encoded, clock: Instant) {
        let mut inner = self.lock();
        let now = Instant::now();
        for member in inner.members.values_mut() {
            if !member.active() {
                member.awaiting = true;
                continue;
            }
            if member.awaiting && !frame.keyframe {
                continue;
            }
            let Some(encoded) = rebase(frame, clock, member.clock) else {
                continue;
            };
            let bytes = encoded.data.len() as u64;
            match member.frames.try_send(encoded) {
                Ok(()) => {
                    if frame.keyframe {
                        member.awaiting = false;
                        member.asked = None;
                    }
                    member.bytes += bytes;
                    member.last = Some(now);
                }
                Err(mpsc::error::TrySendError::Full(_)) => member.awaiting = true,
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        }
    }
    /// The stream's current description.
    pub fn set_output(&self, output: Output) {
        let mut inner = self.lock();
        if inner
            .output
            .as_ref()
            .is_some_and(|(_, current)| *current == output)
        {
            return;
        }
        inner.output_revision += 1;
        inner.output = Some((inner.output_revision, output));
    }
    /// Whether the picture is shown; `false` for a lost or locked desktop.
    pub fn set_visible(&self, visible: bool) {
        let mut inner = self.lock();
        let Some((_, output)) = inner.output.as_ref() else {
            return;
        };
        if output.visible != visible {
            let mut output = output.clone();
            output.visible = visible;
            inner.output_revision += 1;
            inner.output = Some((inner.output_revision, output));
        }
    }
    pub fn set_size(&self, size: (u32, u32)) {
        self.lock().size = size;
    }
    /// Every member's viewer presents AV1 at its declared visible size.
    pub fn av1_visible_size(&self) -> bool {
        self.lock().members.values().all(|m| m.av1_visible_size)
    }
    pub fn set_cursor(&self, cursor: Option<Snapshot>) {
        self.lock().cursor = cursor;
    }
}

/// How a new group's pipeline starts.
type Spawn = dyn Fn(Arc<Group>, Start) + Send + Sync;

pub struct Registry {
    groups: Mutex<Vec<Arc<Group>>>,
    next: AtomicU64,
    spawn: Box<Spawn>,
}

#[cfg(test)]
impl Default for Registry {
    /// A registry whose groups run no pipeline (tests).
    fn default() -> Self {
        Self::new(|_, _| {})
    }
}

/// A group with forwarded members, for the forwarder uplink.
#[derive(Clone)]
pub struct Forwarded {
    pub group: Arc<Group>,
    /// `(participant, track)` of each forwarded member.
    pub members: Vec<(u64, usize)>,
}

/// A new member: where its frames go and on which clock.
pub struct Joining {
    pub frames: mpsc::Sender<Encoded>,
    pub clock: Instant,
    /// Its viewer presents AV1 at the declared visible size.
    pub av1_visible_size: bool,
    /// How a new pipeline starts, if this member opens one.
    pub start: Start,
}

impl Registry {
    /// The callback launches the group's pipeline and returns immediately.
    /// It runs with the registry locked, so it must not join or leave a group.
    pub fn new(spawn: impl Fn(Arc<Group>, Start) + Send + Sync + 'static) -> Self {
        Self {
            groups: Mutex::default(),
            next: AtomicU64::new(1),
            spawn: Box::new(spawn),
        }
    }

    fn groups(&self) -> MutexGuard<'_, Vec<Arc<Group>>> {
        self.groups.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Join the group for `key` (or the closest one at the encoder limit),
    /// or open one.
    pub fn join(
        self: &Arc<Self>,
        key: Key,
        size: (u32, u32),
        limit: usize,
        joining: Joining,
    ) -> Membership {
        self.join_with(key, size, limit, false, joining)
    }

    /// A forwarded participant: share the closest group of the same screen
    /// and format (all forwarded viewers get one stream), else open one.
    pub fn join_forwarded(
        self: &Arc<Self>,
        key: Key,
        size: (u32, u32),
        joining: Joining,
    ) -> Membership {
        self.join_with(key, size, 0, true, joining)
    }

    /// `any`: share the closest group whatever the limit, else open one.
    fn join_with(
        self: &Arc<Self>,
        key: Key,
        size: (u32, u32),
        limit: usize,
        any: bool,
        joining: Joining,
    ) -> Membership {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let member = Member::new(
            joining.frames,
            joining.clock,
            false,
            joining.av1_visible_size,
        );
        let mut groups = self.groups();
        // An ended pipeline takes nobody new.
        let open: Vec<&Arc<Group>> = groups.iter().filter(|g| g.lock().end.is_none()).collect();
        let existing: Vec<(Key, (u32, u32))> = open
            .iter()
            .map(|group| (group.key(), group.lock().size))
            .collect();
        let choice = match choose(&existing, &key, size, limit) {
            Choice::OverLimit if any => Choice::Create,
            choice => choice,
        };
        let group = match choice {
            Choice::Exact(index) | Choice::Closest(index) => {
                let group = open[index].clone();
                group.lock().members.insert(id, member);
                if matches!(choice, Choice::Exact(_)) {
                    tracing::info!(
                        source = %key.source,
                        target = ?key.target,
                        fps = key.fps,
                        "participant joined a shared encoder"
                    );
                } else if any {
                    tracing::info!(
                        source = %key.source,
                        sharing = ?group.key(),
                        "forwarded participant shares the stream of its screen"
                    );
                } else {
                    tracing::info!(
                        source = %key.source,
                        wanted = ?key,
                        sharing = ?group.key(),
                        "encoder limit reached; participant shares the closest encoder"
                    );
                }
                group
            }
            Choice::Create | Choice::OverLimit => {
                if choice == Choice::OverLimit {
                    tracing::warn!(
                        source = %key.source,
                        encoders = groups.len(),
                        "encoder limit reached but no encoder can be shared; opening another"
                    );
                } else {
                    tracing::info!(?key, encoders = groups.len() + 1, "new encoder pipeline");
                }
                let group = Arc::new(Group {
                    key: Mutex::new(key.clone()),
                    serial: id,
                    stopped: Arc::default(),
                    inner: Mutex::new(Inner {
                        size,
                        members: BTreeMap::from([(id, member)]),
                        output_revision: 0,
                        output: None,
                        cursor: None,
                        end: None,
                    }),
                });
                groups.push(group.clone());
                (self.spawn)(group.clone(), joining.start);
                group
            }
        };
        drop(groups);
        Membership {
            registry: self.clone(),
            group,
            id,
            wanted: key,
            output_seen: 0,
            bytes_seen: (Instant::now(), 0),
        }
    }

    /// Groups with forwarded members, in creation order.
    pub fn forwarded(&self) -> Vec<Forwarded> {
        self.groups()
            .iter()
            .filter_map(|group| {
                let members: Vec<(u64, usize)> = group
                    .lock()
                    .members
                    .values()
                    .filter_map(|m| m.forwarded)
                    .collect();
                (!members.is_empty()).then(|| Forwarded {
                    group: group.clone(),
                    members,
                })
            })
            .collect()
    }

    /// Watch `group` for the forwarder: take its frames on `clock`.
    pub fn observe(
        self: &Arc<Self>,
        group: &Arc<Group>,
        frames: mpsc::Sender<Encoded>,
        clock: Instant,
    ) -> Membership {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        // The forwarder's viewers are members of their own.
        group
            .lock()
            .members
            .insert(id, Member::new(frames, clock, true, true));
        Membership {
            registry: self.clone(),
            group: group.clone(),
            id,
            wanted: group.key(),
            output_seen: 0,
            bytes_seen: (Instant::now(), 0),
        }
    }

    /// Change what a member alone in its group watches, in place: the
    /// pipeline keeps its capture and encoder, so a cursor, frame-rate or
    /// quality change is not a new stream. `false`: it joins elsewhere
    /// (others share the stream, the encoder or format differs, or another
    /// group has `key`).
    pub fn retune(&self, membership: &mut Membership, key: &Key) -> bool {
        let groups = self.groups();
        let group = &membership.group;
        let current = group.key();
        let alone = {
            let inner = group.lock();
            inner.end.is_none()
                && inner
                    .members
                    .iter()
                    .all(|(id, member)| *id == membership.id || member.observer)
        };
        let elsewhere = groups.iter().any(|other| {
            !Arc::ptr_eq(other, group) && other.lock().end.is_none() && other.key() == *key
        });
        if !current.can_retune_to(key) || !alone || elsewhere {
            return false;
        }
        *group.key.lock().unwrap_or_else(|e| e.into_inner()) = key.clone();
        membership.wanted = key.clone();
        tracing::info!(?key, "encoder pipeline retuned");
        true
    }

    fn leave(&self, group: &Arc<Group>, id: u64) {
        let mut groups = self.groups();
        let mut inner = group.lock();
        inner.members.remove(&id);
        // Observers alone do not keep a pipeline: nobody watches directly.
        let empty = inner.members.values().all(|member| member.observer);
        if empty {
            inner.end.get_or_insert(End::Stopped);
        }
        drop(inner);
        if empty {
            group.stopped.store(true, Ordering::Release);
            groups.retain(|other| !Arc::ptr_eq(other, group));
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.groups().len()
    }
}

/// A participant's place in a group; leaves on drop.
pub struct Membership {
    registry: Arc<Registry>,
    group: Arc<Group>,
    id: u64,
    /// The key this participant asked for (the group's may differ at the
    /// encoder limit).
    pub wanted: Key,
    output_seen: u64,
    /// The delivered byte count at the last [`Self::delivered_rate`].
    bytes_seen: (Instant, u64),
}

impl Membership {
    /// The key of the group this member is in.
    pub fn group_key(&self) -> Key {
        self.group.key()
    }
    /// True when a participant starts forwarding or changes its forwarded track.
    pub fn set_forwarded(&self, forwarded: Option<(u64, usize)>) -> bool {
        let mut inner = self.group.lock();
        let Some(member) = inner.members.get_mut(&self.id) else {
            return false;
        };
        let newly = forwarded.is_some() && member.forwarded != forwarded;
        member.forwarded = forwarded;
        newly
    }
    /// Why the pipeline ended, if it did.
    pub fn ended(&self) -> Option<End> {
        self.group.lock().end.clone()
    }
    #[cfg(test)]
    fn group_serial(&self) -> u64 {
        self.group.serial
    }
    /// This member's allowance; `None` while it cannot take frames.
    pub fn vote(&self, vote: Option<Vote>) {
        if let Some(member) = self.group.lock().members.get_mut(&self.id) {
            member.vote = vote;
        }
    }
    /// Ask for a keyframe (the next frame this member takes starts one).
    pub fn request_keyframe(&self) {
        if let Some(member) = self.group.lock().members.get_mut(&self.id) {
            member.keyframe = true;
            member.awaiting = true;
            member.asked = Some(Instant::now());
        }
    }
    /// This member's viewer feedback, for the pipeline's reference
    /// decisions (`docs/protocol/rfi-ltr-brief.md` §4.2).
    pub fn report(
        &self,
        held: Option<recovery::Held>,
        request: Option<recovery::Request>,
        rtt: Option<Duration>,
    ) {
        let mut inner = self.group.lock();
        if let Some(member) = inner.members.get_mut(&self.id) {
            if let Some(held) = held {
                member.held = Some((held, Instant::now()));
            }
            if request.is_some() {
                member.recovery = request;
            }
            member.rtt = rtt;
        }
    }
    /// The group's allowance over its active members.
    pub fn aggregate(&self) -> Option<Vote> {
        self.group.aggregate()
    }
    /// Whether other members are in the group at all.
    pub fn has_others(&self) -> bool {
        self.group.lock().members.len() > 1
    }
    /// When this member last got a frame.
    pub fn last_frame(&self) -> Option<Instant> {
        self.group.lock().members.get(&self.id).and_then(|m| m.last)
    }
    /// What this member got since the last call (bit/s).
    pub fn delivered_rate(&mut self) -> Option<u64> {
        let bytes = self
            .group
            .lock()
            .members
            .get(&self.id)
            .map_or(0, |m| m.bytes);
        let now = Instant::now();
        let (at, seen) = self.bytes_seen;
        let elapsed = now.saturating_duration_since(at);
        if elapsed < Duration::from_secs(1) {
            return None;
        }
        self.bytes_seen = (now, bytes);
        Some(((bytes - seen) as f64 * 8.0 / elapsed.as_secs_f64()) as u64)
    }
    /// The stream description, when it changed since last asked.
    pub fn output_changed(&mut self) -> Option<Output> {
        let inner = self.group.lock();
        let (revision, output) = inner.output.as_ref()?;
        if *revision == self.output_seen {
            return None;
        }
        self.output_seen = *revision;
        Some(output.clone())
    }
    pub fn cursor(&self) -> Option<Snapshot> {
        self.group.lock().cursor.clone()
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        self.registry.leave(&self.group, self.id);
    }
}

#[cfg(test)]
mod tests;
