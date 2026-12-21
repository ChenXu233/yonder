//! The forwarder uplink (`docs/protocol/deployment-design.md` §5.4): one
//! connection from this host to the server's forwarder that carries each
//! forwarded encoder group's frames once. Every track watches one group as
//! an observer and sends through the same packetizer, pacing, repair and
//! RS-FEC as a participant's track; the forwarder passes the packets to the
//! participants unchanged.

use super::{Backend, Rooms};
use crate::features::host::lock;
use crate::media::publish::{
    encode_group::{self, Registry},
    format::{Codec, Negotiated},
    parameters,
    recovery::TrackFeedback,
    sending::{self as media, Owner, Sending, Timeline},
};
use anyhow::{Context, Result};
use farwing_net::send::{Bounds, ForwarderFeedback, SendError, Transport, VideoTrack};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
use webrtc::rtp_transceiver::rtp_sender::RTCRtpSender;
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::track::track_local::TrackLocal;
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;

/// One track per encoder the host may run.
pub(super) const TRACKS: usize = encode_group::MAX_ENCODERS;
/// The uplink's sound track: the host's desktop sound, once for everyone.
pub(super) const AUDIO_TRACK: &str = "audio_0";
/// Before the first group output: a stream is not limited below this.
const START: Bounds = Bounds {
    reservation: 2_000_000,
    maximum: 50_000_000,
    initial: 8_000_000,
    probe: 20_000_000,
};
/// The forwarder's limit lapses when it is not repeated within this.
const LIMIT_LAPSE: Duration = Duration::from_secs(1);

/// The forwarder's limit for the forwarded streams (a REMB): what at least
/// half the participants' downlinks carry (`deployment-design.md` §5.4).
#[derive(Default)]
struct Limit {
    latest: Mutex<Option<(u32, Instant)>>,
    /// Main-layer uplink tracks sending, which share the limit.
    tracks: AtomicUsize,
    /// The viewer sessions the forwarder gives the low layer, and when it
    /// last said so (`deployment-design.md` §5.5).
    low: Mutex<(Vec<String>, Option<Instant>)>,
}

impl Limit {
    fn set(&self, bps: u32) {
        let mut latest = lock(&self.latest);
        let previous = latest.filter(|(_, at)| at.elapsed() < LIMIT_LAPSE);
        // The forwarder repeats "any rate" as the largest one.
        if bps == u32::MAX {
            if previous.is_some() {
                tracing::info!("the forwarder no longer limits the forwarded streams");
            }
            *latest = None;
            return;
        }
        if previous.is_none_or(|(old, _)| bps < old / 4 * 3 || bps > old / 3 * 4) {
            tracing::info!(
                limit_bps = bps,
                "the forwarder limits the forwarded streams"
            );
        }
        *latest = Some((bps, Instant::now()));
    }

    fn set_low(&self, sessions: Vec<String>, wake: &tokio::sync::Notify) {
        let mut low = lock(&self.low);
        let changed = low.0 != sessions;
        if changed {
            tracing::info!(?sessions, "the forwarder's low layer viewers");
        }
        *low = (sessions, Some(Instant::now()));
        drop(low);
        if changed {
            // Their encoders change now rather than on the next tick.
            wake.notify_one();
        }
    }

    /// Whether the forwarder gives session `session` the low layer.
    fn low(&self, session: &str) -> bool {
        let low = lock(&self.low);
        low.1.is_some_and(|at| at.elapsed() < LIMIT_LAPSE * 2) && low.0.iter().any(|s| s == session)
    }

    /// One track's share of the limit, while there is one.
    fn per_track(&self) -> Option<u32> {
        let (bps, at) = (*lock(&self.latest))?;
        (at.elapsed() < LIMIT_LAPSE)
            .then(|| bps / self.tracks.load(Ordering::Relaxed).max(1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_tracks_share_the_limit_and_low_layer_assignments_expire() {
        let limit = Limit::default();
        let wake = tokio::sync::Notify::new();
        limit.tracks.store(2, Ordering::Relaxed);
        limit.set(6_000_000);
        assert_eq!(limit.per_track(), Some(3_000_000));
        limit.set_low(vec!["viewer".into()], &wake);
        assert!(limit.low("viewer"));
        assert!(!limit.low("other"));
        lock(&limit.low).1 = Some(Instant::now() - LIMIT_LAPSE * 2);
        assert!(!limit.low("viewer"));
        lock(&limit.latest).as_mut().unwrap().1 = Instant::now() - LIMIT_LAPSE;
        assert_eq!(limit.per_track(), None);
        limit.set(2_000_000);
        limit.set(u32::MAX);
        assert_eq!(limit.per_track(), None);
    }
}

/// The uplink sends while it is open.
#[derive(Clone)]
struct UplinkOwner(CancellationToken);

impl Owner for UplinkOwner {
    fn requested(&self) -> bool {
        !self.0.is_cancelled()
    }
    fn fail(&self, message: SendError) {
        tracing::warn!(%message, "forwarder uplink stream failed");
        self.0.cancel();
    }
    fn frame(&self) {}
}

struct Running {
    serial: u64,
    /// The forwarder's low layer: its own budget, not a share of the limit.
    low: bool,
    /// The source the group encodes (`encode_group::Key::source`).
    source: String,
    cancel: CancellationToken,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    observer: Option<std::thread::JoinHandle<()>>,
}

impl Running {
    fn stop(mut self) {
        self.cancel.cancel();
        for task in self.tasks.drain(..) {
            task.abort();
        }
        if let Some(thread) = self.observer.take() {
            std::thread::spawn(move || {
                let _ = thread.join();
            });
        }
    }
}

struct Slot {
    /// The track's media SSRC.
    ssrc: u32,
    track: Arc<VideoTrack>,
    sender: Arc<RTCRtpSender>,
    transport: Transport,
    /// Sequence numbers and timestamps go on across the groups the track
    /// follows: the forwarder drops packets that seem to repeat.
    clock: Arc<Timeline>,
    running: Option<Running>,
}

/// The uplink's frame cipher in end-to-end mode.
pub(super) use crate::media::publish::sending::Cipher;

/// The forwarding room owns these tasks and stops them on close. Only the
/// platform that supplies audio needs a device or a transmitter.
pub struct AudioFeed {
    pub cancel: CancellationToken,
    pub connected: Arc<AtomicBool>,
    pub transport: Transport,
    pub cipher: Option<Cipher>,
    pub track: Arc<TrackLocalStaticRTP>,
    pub sender: Arc<RTCRtpSender>,
    pub peer: std::sync::Weak<RTCPeerConnection>,
}

pub type ConfigureAudio = Box<dyn Fn(Option<crate::media::audio::encoder::Config>) + Send + Sync>;
pub type StartAudio =
    Box<dyn FnOnce(AudioFeed, &mut Vec<tokio::task::JoinHandle<()>>) -> ConfigureAudio + Send>;

pub(super) struct Uplink {
    registry: Arc<Registry>,
    pc: Arc<RTCPeerConnection>,
    cipher: Option<Cipher>,
    limit: Arc<Limit>,
    audio: Option<ConfigureAudio>,
    slots: Mutex<Vec<Slot>>,
    cancel: CancellationToken,
    state: watch::Receiver<RTCPeerConnectionState>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Uplink {
    /// A connection with [`TRACKS`] send-only video tracks; returns it and
    /// its offer (candidates gathered).
    pub(super) async fn new(
        client: &impl Backend,
        ice_servers: Vec<RTCIceServer>,
        cipher: Option<Cipher>,
        wake: Arc<tokio::sync::Notify>,
    ) -> Result<(Self, String)> {
        let cancel = CancellationToken::new();
        let owner = cancel.clone();
        let transport = Transport::for_owner(
            Arc::new(move || !owner.is_cancelled()),
            cancel.clone(),
            START,
            client.send_config(),
        );
        let pc = farwing_net::rtc::uplink::open(
            &transport,
            ice_servers,
            client.network().load().aggressive_punching,
            false,
            |_| true,
        )
        .await
        .context("create forwarder uplink connection")?;
        let mut slots = Vec::new();
        for index in 0..TRACKS {
            let track = Arc::new(VideoTrack::new(
                index,
                Codec::H264,
                Arc::new(Negotiated::deferred()),
            ));
            let slot_transport = if index == 0 {
                transport.clone()
            } else {
                transport.fork(index)
            };
            let transceiver = pc
                .add_transceiver_from_track(
                    track.clone() as Arc<dyn TrackLocal + Send + Sync>,
                    Some(RTCRtpTransceiverInit {
                        direction: RTCRtpTransceiverDirection::Sendonly,
                        send_encodings: Vec::new(),
                    }),
                )
                .await?;
            let sender = transceiver.sender().await;
            let encodings = sender.get_parameters().await.encodings;
            for encoding in &encodings {
                slot_transport.register_ssrc(encoding.ssrc);
            }
            slots.push(Slot {
                ssrc: encodings.first().map_or(0, |e| e.ssrc),
                track,
                sender,
                transport: slot_transport,
                clock: Timeline::new(),
                running: None,
            });
        }
        // The host's desktop sound, encoded once for every forwarded
        // participant.
        let connected = Arc::new(AtomicBool::new(false));
        let mut tasks = Vec::new();
        let audio = match client.audio() {
            Some(start_audio) => {
                let track = farwing_net::rtc::uplink::opus_track(AUDIO_TRACK, None);
                let sender = pc
                    .add_transceiver_from_track(
                        track.clone() as Arc<dyn TrackLocal + Send + Sync>,
                        Some(RTCRtpTransceiverInit {
                            direction: RTCRtpTransceiverDirection::Sendonly,
                            send_encodings: Vec::new(),
                        }),
                    )
                    .await?
                    .sender()
                    .await;
                Some(start_audio(
                    AudioFeed {
                        cancel: cancel.clone(),
                        connected: connected.clone(),
                        transport: transport.clone(),
                        cipher: cipher.clone(),
                        track,
                        sender,
                        peer: Arc::downgrade(&pc),
                    },
                    &mut tasks,
                ))
            }
            None => None,
        };
        let (state_tx, state) = watch::channel(RTCPeerConnectionState::New);
        farwing_net::rtc::uplink::bind(
            &pc,
            &slots[0].sender,
            &transport,
            move |state| {
                tracing::info!(?state, "forwarder uplink state changed");
                connected.store(
                    state == RTCPeerConnectionState::Connected,
                    Ordering::Release,
                );
                let _ = state_tx.send(state);
            },
            |transport, route| {
                tracing::info!(route, "forwarder uplink path");
                transport.selected_route(route);
            },
        );
        for slot in &slots {
            let repairs = slot.transport.clone();
            tasks.push(tokio::spawn(async move { repairs.repairs().await }));
            let fec = slot.transport.clone();
            tasks.push(tokio::spawn(async move { fec.fec_worker().await }));
        }
        let control = transport.clone();
        tasks.push(tokio::spawn(async move { control.control().await }));
        let probes = transport.clone();
        tasks.push(tokio::spawn(async move { probes.probes().await }));
        let limit = Arc::new(Limit::default());
        let zero_limit = limit.clone();
        tasks.push(farwing_net::send::spawn_connection_feedback(
            &slots[0].sender,
            transport.clone(),
            cancel.clone(),
            Some(Box::new(move |feedback| match feedback {
                ForwarderFeedback::Limit(bps) => zero_limit.set(bps),
                ForwarderFeedback::LowLayer(sessions) => zero_limit.set_low(sessions, &wake),
            })),
        ));
        let offer = pc.create_offer(None).await?;
        let mut gathered = pc.gathering_complete_promise().await;
        pc.set_local_description(offer).await?;
        // The forwarder answers checks from any address: host candidates
        // suffice, relayed ones need not be waited for.
        let _ = tokio::time::timeout(Duration::from_secs(1), gathered.recv()).await;
        let offer = pc
            .local_description()
            .await
            .context("missing uplink offer")?
            .sdp;
        Ok((
            Self {
                registry: client.encoders(),
                pc,
                cipher,
                limit,
                audio,
                slots: Mutex::new(slots),
                cancel,
                state,
                tasks,
            },
            offer,
        ))
    }

    /// The forwarder's answer.
    pub(super) async fn answer(&self, sdp: String) -> Result<()> {
        let description = RTCSessionDescription::answer(sdp)?;
        let audio = crate::media::audio::encoder::remote_config(&description)?;
        self.pc
            .set_remote_description(description)
            .await
            .context("install the forwarder's answer")?;
        if let Some(sound) = &self.audio {
            sound(audio);
        }
        Ok(())
    }

    /// The main stream's track of the screen low-layer track `track` encodes
    /// (`None`: `track` is not the low layer, or nobody watches that screen
    /// on the main stream).
    pub(super) fn main_track(&self, track: &str) -> Option<String> {
        let index: usize = track.strip_prefix("video_")?.parse().ok()?;
        let slots = lock(&self.slots);
        let low = slots.get(index)?.running.as_ref().filter(|r| r.low)?;
        let main = slots.iter().position(|s| {
            s.running
                .as_ref()
                .is_some_and(|r| !r.low && !r.cancel.is_cancelled() && r.source == low.source)
        })?;
        Some(format!("video_{main}"))
    }

    /// The media SSRC of uplink track `track` (`video_<slot>`).
    pub(super) fn ssrc(&self, track: &str) -> Option<u32> {
        let index: usize = track.strip_prefix("video_")?.parse().ok()?;
        lock(&self.slots).get(index).map(|slot| slot.ssrc)
    }

    /// Whether the forwarder gives viewer session `session` the low layer.
    pub(super) fn low(&self, session: &str) -> bool {
        self.limit.low(session)
    }

    /// The uplink carries the host's sound.
    pub(super) fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    /// Failed or closed for good.
    pub(super) fn failed(&self) -> bool {
        matches!(
            *self.state.borrow(),
            RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
        )
    }

    /// Watch the forwarded encoder groups: each gets a track (while there
    /// are tracks), groups no longer forwarded release theirs. Returns each
    /// forwarded participant's tracks: `(participant, its track) -> uplink
    /// track ID`.
    pub(super) fn reconcile<B: Backend>(
        &self,
        rooms: &Arc<Rooms<B>>,
    ) -> BTreeMap<(u64, usize), String> {
        let forwarded = self.registry.forwarded();
        let mut slots = lock(&self.slots);
        // Release tracks of groups that ended or are no longer forwarded.
        for slot in slots.iter_mut() {
            let keep = slot.running.as_ref().is_some_and(|running| {
                !running.cancel.is_cancelled()
                    && forwarded.iter().any(|f| f.group.serial() == running.serial)
            });
            if !keep && let Some(running) = slot.running.take() {
                running.stop();
            }
        }
        let mut mapping = BTreeMap::new();
        for group in &forwarded {
            let serial = group.group.serial();
            let index = match slots
                .iter()
                .position(|s| s.running.as_ref().is_some_and(|r| r.serial == serial))
            {
                Some(index) => index,
                None => {
                    let Some(index) = slots.iter().position(|s| s.running.is_none()) else {
                        tracing::warn!(serial, "no uplink track left for a forwarded group");
                        continue;
                    };
                    let running = self.start(index, &slots[index], group, Arc::downgrade(rooms));
                    tracing::info!(track = index, key = ?group.group.key(), "uplink track follows an encoder group");
                    slots[index].running = Some(running);
                    index
                }
            };
            for member in &group.members {
                mapping.insert(*member, format!("video_{index}"));
            }
        }
        self.limit.tracks.store(
            slots
                .iter()
                .filter(|s| s.running.as_ref().is_some_and(|r| !r.low))
                .count(),
            Ordering::Relaxed,
        );
        mapping
    }

    pub(super) async fn close(&self) {
        self.cancel.cancel();
        let running: Vec<Running> = lock(&self.slots)
            .iter_mut()
            .filter_map(|s| s.running.take())
            .collect();
        for running in running {
            running.stop();
        }
        for task in &self.tasks {
            task.abort();
        }
        let _ = self.pc.close().await;
    }

    /// Starts uplink track `index` on `group`.
    fn start<B: Backend>(
        &self,
        index: usize,
        slot: &Slot,
        group: &encode_group::Forwarded,
        rooms: std::sync::Weak<Rooms<B>>,
    ) -> Running {
        let cancel = self.cancel.child_token();
        let limit = self.limit.clone();
        let timeline = slot.clock.clone();
        let keyframe = Arc::new(AtomicBool::new(true));
        let (frames_tx, frames) = mpsc::channel(1);
        let owner = UplinkOwner(cancel.clone());
        let reports = media::spawn_reports(
            index,
            &timeline,
            slot.sender.clone(),
            Arc::downgrade(&self.pc),
            cancel.clone(),
            owner.clone(),
            Arc::new(AtomicBool::new(true)),
        );
        let track_feedback = Arc::new(TrackFeedback::default());
        let feedback = media::spawn_feedback(
            index,
            slot.sender.clone(),
            slot.transport.clone(),
            cancel.clone(),
            Arc::default(),
            track_feedback.clone(),
            keyframe.clone(),
        );
        let sending = media::spawn_sending(
            Sending {
                index,
                capture_index: 0,
                timeline: timeline.clone(),
                track: slot.track.clone(),
                extension_sender: slot.sender.clone(),
                sending_formats: Arc::new(Negotiated::deferred()),
                sending_keyframe: keyframe.clone(),
                transport: slot.transport.clone(),
                send_handle: owner,
                sent_feedback: track_feedback,
                send_cancel: cancel.clone(),
                sent_first_frame: Arc::new(AtomicBool::new(false)),
                worker_started: Instant::now(),
                encrypt: self.cipher.clone().map(media::seal_frame),
            },
            frames,
        );
        let low = group.group.key().low;
        let ssrc = slot.ssrc;
        let mut membership = self
            .registry
            .observe(&group.group, frames_tx, timeline.started);
        let transport = slot.transport.clone();
        let observer_cancel = cancel.clone();
        let observer = std::thread::Builder::new()
            .name("host-uplink".into())
            .spawn(move || {
                transport.configure(START);
                while !observer_cancel.is_cancelled() {
                    if membership.ended().is_some() {
                        tracing::info!(track = index, "forwarded encoder group ended");
                        observer_cancel.cancel();
                        if let Some(rooms) = rooms.upgrade() {
                            rooms.wake();
                        }
                        break;
                    }
                    if let Some(output) = membership.output_changed() {
                        // The group's tier is fixed while it runs: its ceiling,
                        // without probing toward a tier it will not use.
                        transport.configure(parameters::fixed(
                            output.format,
                            output.target,
                            output.budget_size,
                            output.fps,
                        ));
                        transport.fps(output.fps);
                    }
                    let ready = transport.media_ready();
                    // The forwarder's limit: participants who cannot carry it
                    // stall rather than lower everyone's picture.
                    let peak = transport.media_rate();
                    let cap = (!low).then(|| limit.per_track()).flatten();
                    membership.vote(ready.then(|| encode_group::Vote {
                        peak: cap.map_or(peak, |cap| peak.min(cap)),
                        ratio: transport.cwnd_ratio(),
                        fps: 0,
                    }));
                    // The pipeline sends the frames; a forwarder PLI starts over.
                    if ready && keyframe.swap(false, Ordering::AcqRel) {
                        membership.request_keyframe();
                    }
                    // Its receivers recover as if their own repair were refused.
                    if transport.take_repair_refused()
                        && let Some(rooms) = rooms.upgrade()
                    {
                        rooms.repair_refused(ssrc);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
            .ok();
        Running {
            serial: group.group.serial(),
            low,
            source: group.group.key().source.clone(),
            cancel,
            tasks: vec![reports, feedback, sending],
            observer,
        }
    }
}
