//! Being in a voice channel or a call (`docs/protocol/chat-design.md`
//! §7, §10): the connections, frame keys and who is there. A channel goes
//! through the forwarder (an uplink this device offers, a downlink the
//! forwarder offers); a call goes straight to the other device, each side
//! signing its description's fingerprints.

use super::keys::{DeviceKeys, FRAME_KEY};
use super::settings::VoiceSettings;
use super::uplink::{ChatUplink, Quality};
use crate::account::client::AccountClient;
use crate::media::frame_crypto::{Decryptor, FrameKey};
use crate::media::publish::{
    sending::{Cipher, config},
    video::Capture,
};
use crate::session::controller::connection::{ConnectionPeer, ServiceClient};
use anyhow::{Context, Result, anyhow, bail};
use farwing_net::rtc::{
    controller::rtc_ice_servers,
    voice::publish::{Layout, follow_loss, gathered},
};
use farwing_protocol::chat::{
    Call, CallSignal, Id, VoiceDescription, VoiceJoined, VoiceKeyPush, VoiceKeys, VoiceMode,
    VoiceOffer, VoiceParticipant, call_signal_message, sdp_fingerprints, track, types,
};
use farwing_protocol::realtime::{Envelope, IceServer};
use reqwest::Method;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use std::sync::atomic::{AtomicBool, AtomicU64};
use webrtc::track::{
    track_local::track_local_static_rtp::TrackLocalStaticRTP, track_remote::TrackRemote,
};

/// Audio operations used by both the voice sessions and the chat service.
/// The standard implementation is in farwing-audio.
pub trait AudioEngine: Clone + Send + Sync + 'static {
    fn set_track(&self, track: Option<Arc<TrackLocalStaticRTP>>);
    fn set_bitrate(&self, kbps: u32);
    fn report_loss(&self, fraction_lost: u8);
    fn set_e2ee(&self, on: bool);
    fn set_key(&self, key: FrameKey);
    fn cipher(&self) -> Option<Cipher>;
    fn add_key(&self, participant: u32, key: FrameKey);
    fn decryptor(&self, participant: u32) -> Arc<Mutex<Decryptor>>;
    fn e2ee(&self) -> bool;
    fn set_self(&self, muted: bool, deafened: bool);
    fn set_server(&self, muted: bool, deafened: bool);
    fn receive(&self, participant: u32, user: &str, track: Arc<TrackRemote>);
    fn receive_share(&self, participant: u32, user: &str, track: Arc<TrackRemote>);
    fn forget(&self, participant: u32);
    fn take_toggles(&self) -> u8;
    fn capture_error(&self) -> Option<String>;
    fn set_settings(&self, settings: &VoiceSettings);
    fn speaking(&self) -> (Vec<u32>, bool);
    fn input_level(&self) -> f32;
    fn close(&self) -> impl Future<Output = ()> + Send;
}

/// The application provides device access and the picture type its renderer consumes.
/// Capture and decoding run on dedicated threads and can own thread-affine objects.
pub trait Backend: Clone + Send + Sync + 'static {
    type Client: ServiceClient;
    type Engine: AudioEngine;
    type Picture: Clone + Send + 'static;
    type Shown: Clone + PartialEq + Send + Sync + 'static;
    type Sound: Send + 'static;
    type Capture: Capture;

    fn audio(&self, settings: VoiceSettings) -> Self::Engine;
    fn send_config(&self) -> farwing_net::send::Config {
        config()
    }
    fn camera(&self, spec: &crate::media::camera::Spec) -> Result<Self::Capture>;
    fn share(&self, shown: &Self::Shown) -> Result<Self::Capture>;
    fn whole_screen(&self, shown: &Self::Shown) -> bool;
    fn start_sound(
        &self,
        track: Arc<TrackLocalStaticRTP>,
        cipher: Option<Cipher>,
        shown: &Self::Shown,
    ) -> Result<Self::Sound>;
    fn decode(
        &self,
        frames: &std::sync::mpsc::Receiver<(Vec<u8>, bool)>,
        picture: &Mutex<Option<Self::Picture>>,
        count: &AtomicU64,
        wants_keyframe: &AtomicBool,
        large: bool,
    ) -> Result<()>;
    fn dimensions(&self, picture: &Self::Picture) -> (u32, u32);
}

/// A replaced key is used this long after the new one is handed out.
const KEY_SWITCH: Duration = Duration::from_secs(2);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a voice connection tells the chat service (and the page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The media connections are up (`true`) or lost.
    Connected(bool),
    Failed(String),
}

// ================================================================= channel

pub struct ChannelVoice<B: Backend> {
    pub channel: Id,
    pub participant: u32,
    pub mode: VoiceMode,
    pub engine: B::Engine,
    client: Arc<B::Client>,
    keys: Arc<DeviceKeys>,
    outgoing: mpsc::UnboundedSender<Envelope>,
    ice: Vec<IceServer>,
    uplink: ChatUplink<B>,
    downlink: tokio::sync::Mutex<Option<Arc<RTCPeerConnection>>>,
    /// The share's description in the voice state.
    screen: Mutex<Option<farwing_protocol::chat::VoiceScreen>>,
    /// Self mute and deafen as last told, sent again with the share.
    me: Mutex<(bool, bool)>,
    /// Republishing one at a time.
    publishing: tokio::sync::Mutex<()>,
    /// A task follows the share (`follow_share`).
    pub following: std::sync::atomic::AtomicBool,
    participants: Mutex<HashMap<u32, VoiceParticipant>>,
    /// (ID, key) of this device's frame key.
    key: Mutex<(u8, [u8; FRAME_KEY])>,
    events: mpsc::UnboundedSender<Event>,
    /// The cameras and screens watched.
    pub pictures: super::video::Pictures<B>,
    /// The tracks last asked for (`watch`).
    watched: tokio::sync::Mutex<Vec<(u32, String)>>,
}

impl<B: Backend> ChannelVoice<B> {
    /// Joins `channel`; the media connects in the background.
    #[allow(clippy::too_many_arguments)]
    pub async fn join(
        backend: B,
        client: Arc<B::Client>,
        keys: Arc<DeviceKeys>,
        outgoing: mpsc::UnboundedSender<Envelope>,
        channel: Id,
        settings: VoiceSettings,
        muted: bool,
        deafened: bool,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<Arc<Self>> {
        let joined: VoiceJoined = serde_json::from_value(
            client
                .account()
                .chat(
                    Method::POST,
                    &format!("/api/v2/chat/channels/{channel}/voice/join"),
                    Some(json!({"self_muted": muted, "self_deafened": deafened})),
                )
                .await?,
        )?;
        // Nothing leaves this device unencrypted when it accepts only
        // end-to-end encryption.
        if joined.mode == VoiceMode::Compatible
            && <<B::Client as ServiceClient>::Peer as ConnectionPeer>::network()
                .current()
                .e2ee_only
        {
            Self::leave(&client, channel).await;
            anyhow::bail!("{}", crate::i18n::t().voice.e2ee_only);
        }
        let engine = backend.audio(settings);
        engine.set_e2ee(joined.mode == VoiceMode::E2ee);
        engine.set_bitrate(joined.bitrate_kbps);
        engine.set_self(muted, deafened);
        let key = (0u8, FrameKey::generate());
        let setup = async {
            engine.set_key(FrameKey::new(key.0, &key.1)?);
            let cipher = (joined.mode == VoiceMode::E2ee)
                .then(|| engine.cipher())
                .flatten();
            ChatUplink::new(
                backend.clone(),
                rtc_ice_servers(&joined.ice_servers),
                cipher,
                Layout::Channel,
            )
            .await
        };
        let uplink = match setup.await {
            Ok(uplink) => uplink,
            Err(error) => {
                // The server already admitted us, but there is no session to own the engine.
                tokio::join!(engine.close(), Self::leave(&client, channel));
                return Err(error);
            }
        };
        let voice = Arc::new(Self {
            channel,
            participant: joined.participant,
            mode: joined.mode,
            engine,
            client,
            keys,
            outgoing,
            ice: joined.ice_servers.clone(),
            uplink,
            downlink: tokio::sync::Mutex::new(None),
            screen: Mutex::new(None),
            me: Mutex::new((muted, deafened)),
            publishing: tokio::sync::Mutex::new(()),
            following: std::sync::atomic::AtomicBool::new(false),
            pictures: super::video::Pictures::new(backend),
            watched: tokio::sync::Mutex::new(Vec::new()),
            participants: Mutex::new(
                joined
                    .participants
                    .iter()
                    .map(|p| (p.participant, p.clone()))
                    .collect(),
            ),
            key: Mutex::new(key),
            events,
        });
        let others: Vec<VoiceParticipant> = joined
            .participants
            .into_iter()
            .filter(|p| p.participant != voice.participant)
            .collect();
        tracing::info!(%channel, participant = voice.participant, mode = ?voice.mode, "voice channel joined");
        voice.hand_key(&others).await;
        let v = Arc::clone(&voice);
        tokio::spawn(async move {
            if let Err(e) = v.publish().await {
                tracing::warn!(error = %format!("{e:#}"), "voice uplink failed");
                let _ = v.events.send(Event::Failed(format!("{e:#}")));
            }
        });
        Ok(voice)
    }

    async fn publish(&self) -> Result<()> {
        let engine = self.engine.clone();
        follow_loss(Arc::clone(&self.uplink.mic_sender), move |loss| {
            engine.report_loss(loss)
        });
        let events = self.events.clone();
        self.uplink.on_state(move |state| match state {
            RTCPeerConnectionState::Connected => {
                let _ = events.send(Event::Connected(true));
            }
            RTCPeerConnectionState::Failed | RTCPeerConnectionState::Disconnected => {
                let _ = events.send(Event::Connected(false));
            }
            _ => {}
        });
        self.republish().await?;
        self.engine.set_track(Some(Arc::clone(&self.uplink.mic)));
        tracing::info!(channel = %self.channel, "voice uplink published");
        Ok(())
    }

    /// Offers the uplink as it is now: the mic, and the pictures and
    /// sound it sends.
    async fn republish(&self) -> Result<()> {
        let _one = self.publishing.lock().await;
        let offer = self.uplink.pc.create_offer(None).await?;
        let sdp = gathered(&self.uplink.pc, offer, Layout::Channel).await?;
        let camera = self.uplink.camera_on();
        let screen = lock(&self.screen).clone();
        let tracks: Vec<serde_json::Value> = self
            .uplink
            .mids()
            .await
            .into_iter()
            .filter(|(kind, _)| match kind.as_str() {
                track::MIC => true,
                track::CAM_HI | track::CAM_LO => camera,
                track::SCREEN | track::SCREEN_720 => screen.is_some(),
                track::SCREEN_AUDIO => screen.as_ref().is_some_and(|s| s.audio),
                _ => false,
            })
            .map(|(kind, mid)| json!({"mid": mid, "kind": kind}))
            .collect();
        let answer: VoiceDescription = serde_json::from_value(
            self.client
                .account()
                .chat(
                    Method::PUT,
                    &format!("/api/v2/chat/channels/{}/voice/publish", self.channel),
                    Some(json!({"sdp": sdp, "tracks": tracks})),
                )
                .await?,
        )?;
        self.uplink
            .pc
            .set_remote_description(RTCSessionDescription::answer(answer.sdp)?)
            .await?;
        Ok(())
    }

    /// Turns the camera on (`spec`) or off.
    pub async fn set_camera(&self, spec: Option<crate::media::camera::Spec>) -> Result<()> {
        match spec {
            Some(spec) => self.uplink.start_camera(spec),
            None => self.uplink.stop_camera(),
        }
        self.republish().await
    }

    /// This device's own camera or share as it sends it.
    pub fn own_picture(&self, kind: &str) -> Option<B::Picture> {
        self.uplink.own_picture(kind)
    }

    /// Shares `shown` at `quality` (with its sound or not), or stops.
    pub async fn set_screen(&self, share: Option<(B::Shown, Quality, bool)>) -> Result<()> {
        *lock(&self.screen) = self.uplink.set_share(share);
        self.republish().await?;
        self.tell_state().await;
        Ok(())
    }

    /// Follows the share's capture: tells a minimized window, stops the
    /// share when its capture ended. False once nothing is shared.
    pub async fn follow_share(&self) -> bool {
        let Some((minimized, ended)) = self.uplink.share_state() else {
            return false;
        };
        if ended {
            let _ = self.set_screen(None).await;
            return false;
        }
        let changed = match lock(&self.screen).as_mut() {
            Some(screen) if screen.minimized != minimized => {
                screen.minimized = minimized;
                true
            }
            _ => false,
        };
        if changed {
            self.tell_state().await;
        }
        true
    }

    /// The cameras and screens this device watches now (all mics come
    /// anyway): (participant, kind).
    pub async fn watch(&self, mut tracks: Vec<(u32, String)>) {
        tracks.sort();
        tracks.dedup();
        let mut watched = self.watched.lock().await;
        if *watched == tracks {
            return;
        }
        let body = farwing_protocol::chat::VoiceSubscribe {
            tracks: tracks
                .iter()
                .map(
                    |(participant, kind)| farwing_protocol::chat::VoiceTrackRef {
                        participant: *participant,
                        kind: kind.clone(),
                    },
                )
                .collect(),
        };
        match self
            .client
            .account()
            .chat(
                Method::PUT,
                &format!("/api/v2/chat/channels/{}/voice/subscribe", self.channel),
                Some(serde_json::to_value(&body).unwrap_or_default()),
            )
            .await
        {
            Ok(_) => *watched = tracks,
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "voice pictures not chosen"),
        }
    }

    /// Someone watches the share's 720p30 copy (`voice.demand`).
    pub fn demand(&self, kinds: &[String]) {
        self.uplink
            .set_copy(kinds.iter().any(|k| k == track::SCREEN_720));
    }

    pub fn camera_on(&self) -> bool {
        self.uplink.camera_on()
    }

    pub fn screen(&self) -> Option<farwing_protocol::chat::VoiceScreen> {
        lock(&self.screen).clone()
    }

    /// The voice state this device describes: mute, deafen, the share.
    async fn tell_state(&self) {
        let (muted, deafened) = *lock(&self.me);
        let screen = lock(&self.screen).clone();
        let _ = self
            .client
            .account()
            .chat(
                Method::PUT,
                &format!("/api/v2/chat/channels/{}/voice/state", self.channel),
                Some(json!({"self_muted": muted, "self_deafened": deafened, "screen": screen})),
            )
            .await;
    }

    /// This device's key, sealed to each of `to`.
    async fn hand_key(&self, to: &[VoiceParticipant]) {
        if self.mode != VoiceMode::E2ee || to.is_empty() {
            return;
        }
        let (id, key) = *lock(&self.key);
        let scope = self.channel.to_string();
        let boxes: Vec<_> = to
            .iter()
            .filter(|p| p.device_id != self.keys.device_id())
            .filter_map(|p| {
                self.keys
                    .seal(&scope, self.participant, &p.device_id, &p.x25519, id, &key)
                    .ok()
            })
            .collect();
        if boxes.is_empty() {
            return;
        }
        let body = VoiceKeys { key_id: id, boxes };
        if let Err(e) = self
            .client
            .account()
            .chat(
                Method::POST,
                &format!("/api/v2/chat/channels/{}/voice/keys", self.channel),
                Some(serde_json::to_value(&body).unwrap_or_default()),
            )
            .await
        {
            tracing::warn!(error = %format!("{e:#}"), "voice keys not handed out");
        }
    }

    /// The forwarder's next downlink description.
    pub async fn offer(self: &Arc<Self>, offer: VoiceOffer) {
        if let Err(e) = self.answer(offer).await {
            tracing::warn!(error = %format!("{e:#}"), "voice downlink offer not answered");
        }
    }

    async fn answer(self: &Arc<Self>, offer: VoiceOffer) -> Result<()> {
        let mut downlink = self.downlink.lock().await;
        if downlink.is_none() {
            let pc = farwing_net::rtc::voice::open_downlink(rtc_ice_servers(&self.ice)).await?;
            let weak = Arc::downgrade(self);
            let weak_pc = Arc::downgrade(&pc);
            pc.on_track(Box::new(move |track, _, _| {
                if let Some(v) = weak.upgrade()
                    && let Some((p, kind)) =
                        farwing_protocol::chat::track::parse(&track.stream_id())
                {
                    let user = lock(&v.participants)
                        .get(&p)
                        .map(|x| x.user_id.clone())
                        .unwrap_or_default();
                    match kind {
                        track::MIC => {
                            tracing::info!(participant = p, "voice track");
                            v.engine.receive(p, &user, track);
                        }
                        track::SCREEN_AUDIO => v.engine.receive_share(p, &user, track),
                        track::CAM_HI | track::CAM_LO | track::SCREEN | track::SCREEN_720 => {
                            let decryptor = v.engine.e2ee().then(|| v.engine.decryptor(p));
                            v.pictures
                                .receive(p, kind, track, decryptor, weak_pc.clone());
                        }
                        _ => {}
                    }
                }
                Box::pin(async {})
            }));
            *downlink = Some(pc);
        }
        let pc = downlink.as_ref().expect("set above");
        pc.set_remote_description(RTCSessionDescription::offer(offer.sdp)?)
            .await?;
        let answer = pc.create_answer(None).await?;
        let sdp = gathered(pc, answer, Layout::Channel).await?;
        let reply = VoiceOffer {
            channel_id: self.channel,
            generation: offer.generation,
            sdp,
        };
        self.outgoing
            .send(Envelope::new(types::VOICE_ANSWER, reply))
            .map_err(|_| anyhow!("chat connection closed"))?;
        tracing::info!(generation = offer.generation, "voice downlink answered");
        Ok(())
    }

    /// Who is in the channel now: new people get this device's key; those
    /// who left take their sounds with them and the key changes.
    pub async fn state(&self, participants: Vec<VoiceParticipant>) {
        let (joined, left) = {
            let mut current = lock(&self.participants);
            let next: HashMap<u32, VoiceParticipant> = participants
                .into_iter()
                .map(|p| (p.participant, p))
                .collect();
            let joined: Vec<VoiceParticipant> = next
                .values()
                .filter(|p| !current.contains_key(&p.participant))
                .cloned()
                .collect();
            let left: Vec<u32> = current
                .keys()
                .filter(|p| !next.contains_key(p))
                .copied()
                .collect();
            if let Some(me) = next.get(&self.participant) {
                self.engine.set_server(me.server_muted, me.server_deafened);
            }
            *current = next;
            (joined, left)
        };
        for p in &left {
            self.engine.forget(*p);
            self.pictures.forget(*p);
        }
        if !left.is_empty() && self.mode == VoiceMode::E2ee {
            // Those who left must not hear what comes next.
            let next = {
                let mut key = lock(&self.key);
                *key = (key.0.wrapping_add(1), FrameKey::generate());
                *key
            };
            let everyone: Vec<VoiceParticipant> = lock(&self.participants)
                .values()
                .filter(|p| p.participant != self.participant)
                .cloned()
                .collect();
            self.hand_key(&everyone).await;
            let engine = self.engine.clone();
            tokio::spawn(async move {
                tokio::time::sleep(KEY_SWITCH).await;
                if let Ok(k) = FrameKey::new(next.0, &next.1) {
                    engine.set_key(k);
                }
            });
        } else if !joined.is_empty() {
            self.hand_key(&joined).await;
        }
    }

    /// A participant's frame key for this device.
    pub fn key(&self, push: &VoiceKeyPush) {
        let sender = lock(&self.participants)
            .get(&push.participant)
            .map(|p| p.ed25519.clone());
        let Some(sender) = sender else { return };
        match self.keys.open(&self.channel.to_string(), push, &sender) {
            Ok((key, id)) => {
                if let Ok(k) = FrameKey::new(id, &key) {
                    self.engine.add_key(push.participant, k);
                }
            }
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), participant = push.participant, "voice key refused")
            }
        }
    }

    pub async fn set_self(&self, muted: bool, deafened: bool) {
        self.engine.set_self(muted, deafened);
        *lock(&self.me) = (muted, deafened);
        self.tell_state().await;
    }

    async fn leave(client: &B::Client, channel: Id) {
        let _ = client
            .account()
            .chat(
                Method::POST,
                &format!("/api/v2/chat/channels/{channel}/voice/leave"),
                None,
            )
            .await;
    }

    /// Leaves (`tell`: the server does not know yet).
    pub async fn close(&self, tell: bool) {
        if tell {
            Self::leave(&self.client, self.channel).await;
        }
        self.engine.set_track(None);
        self.uplink.close().await;
        self.pictures.close();
        if let Some(pc) = self.downlink.lock().await.take() {
            let _ = pc.close().await;
        }
        self.engine.close().await;
    }
}

// ==================================================================== call

pub struct CallVoice<B: Backend> {
    backend: B,
    pub call: Mutex<Call>,
    pub engine: B::Engine,
    client: Arc<B::Client>,
    identity: crate::account::api::ClientIdentity,
    outgoing: mpsc::UnboundedSender<Envelope>,
    /// The connection to the other device, with this device's tracks.
    link: tokio::sync::Mutex<Option<Arc<ChatUplink<B>>>>,
    events: mpsc::UnboundedSender<Event>,
    /// The other device's camera and screen (participant 1).
    pub pictures: super::video::Pictures<B>,
    /// This device's share, as described to the interface.
    screen: Mutex<Option<farwing_protocol::chat::VoiceScreen>>,
    /// A task follows the share (`follow_share`).
    pub following: std::sync::atomic::AtomicBool,
}

impl<B: Backend> CallVoice<B> {
    /// A call this device makes (`call` as the server answered) or
    /// answers.
    pub fn new(
        backend: B,
        client: Arc<B::Client>,
        outgoing: mpsc::UnboundedSender<Envelope>,
        call: Call,
        settings: VoiceSettings,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<Arc<Self>> {
        let identity = client
            .account()
            .device_identity()
            .context("no device identity")?;
        let engine = backend.audio(settings);
        // The media goes between the two devices: its own encryption is
        // end to end (the fingerprints are signed).
        engine.set_e2ee(false);
        engine.set_bitrate(64);
        Ok(Arc::new(Self {
            backend: backend.clone(),
            call: Mutex::new(call),
            engine,
            client,
            identity,
            outgoing,
            link: tokio::sync::Mutex::new(None),
            events,
            pictures: super::video::Pictures::new(backend),
            screen: Mutex::new(None),
            following: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    pub fn id(&self) -> String {
        lock(&self.call).id.clone()
    }

    fn i_called(&self) -> bool {
        lock(&self.call).caller_device == self.identity.device_id
    }

    /// The other device's key.
    fn peer_key(&self) -> String {
        let call = lock(&self.call);
        if call.caller_device == self.identity.device_id {
            call.callee_key.clone()
        } else {
            call.caller_key.clone()
        }
    }

    fn peer_user(&self) -> String {
        let call = lock(&self.call);
        if call.caller_device == self.identity.device_id {
            call.callee.user_id.clone()
        } else {
            call.caller.user_id.clone()
        }
    }

    async fn link(self: &Arc<Self>) -> Result<Arc<ChatUplink<B>>> {
        let mut slot = self.link.lock().await;
        if let Some(link) = slot.as_ref() {
            return Ok(Arc::clone(link));
        }
        let servers = lock(&self.call).ice_servers.clone();
        let link = Arc::new(
            ChatUplink::new(
                self.backend.clone(),
                rtc_ice_servers(&servers),
                None,
                Layout::Call,
            )
            .await?,
        );
        let engine = self.engine.clone();
        follow_loss(Arc::clone(&link.mic_sender), move |loss| {
            engine.report_loss(loss)
        });
        self.engine.set_track(Some(Arc::clone(&link.mic)));
        let weak = Arc::downgrade(self);
        let weak_pc = Arc::downgrade(&link.pc);
        link.pc.on_track(Box::new(move |track, _, transceiver| {
            if let Some(v) = weak.upgrade() {
                // Both sides lay their sections out alike: the kind is the section's.
                let kind = transceiver
                    .mid()
                    .and_then(|mid| mid.parse::<usize>().ok())
                    .and_then(|index| Layout::CALL_SECTIONS.get(index).copied())
                    .unwrap_or(track::MIC);
                let user = v.peer_user();
                match kind {
                    track::MIC => v.engine.receive(1, &user, track),
                    track::SCREEN_AUDIO => v.engine.receive_share(1, &user, track),
                    _ => v.pictures.receive(1, kind, track, None, weak_pc.clone()),
                }
            }
            Box::pin(async {})
        }));
        let events = self.events.clone();
        link.on_state(move |state| match state {
            RTCPeerConnectionState::Connected => {
                let _ = events.send(Event::Connected(true));
            }
            RTCPeerConnectionState::Failed => {
                let _ = events.send(Event::Connected(false));
            }
            _ => {}
        });
        *slot = Some(Arc::clone(&link));
        Ok(link)
    }

    /// Turns the camera on (`spec`) or off.
    pub async fn set_camera(
        self: &Arc<Self>,
        spec: Option<crate::media::camera::Spec>,
    ) -> Result<()> {
        let link = self.link().await?;
        match spec {
            Some(spec) => link.start_camera(spec),
            None => link.stop_camera(),
        }
        Ok(())
    }

    pub fn camera_on(&self) -> bool {
        self.link
            .try_lock()
            .ok()
            .and_then(|l| l.as_ref().map(|l| l.camera_on()))
            .unwrap_or(false)
    }

    /// This device's own camera or share as it sends it.
    pub fn own_picture(&self, kind: &str) -> Option<B::Picture> {
        self.link.try_lock().ok()?.as_ref()?.own_picture(kind)
    }

    /// Shares `shown` at `quality` (with its sound or not), or stops.
    pub async fn set_screen(
        self: &Arc<Self>,
        share: Option<(B::Shown, Quality, bool)>,
    ) -> Result<()> {
        let link = self.link().await?;
        *lock(&self.screen) = link.set_share(share);
        Ok(())
    }

    pub fn screen(&self) -> Option<farwing_protocol::chat::VoiceScreen> {
        lock(&self.screen).clone()
    }

    /// Follows the share's capture: stops the share when its capture
    /// ended. False once nothing is shared.
    pub async fn follow_share(self: &Arc<Self>) -> bool {
        let link = self.link.lock().await.clone();
        let Some((minimized, ended)) = link.as_ref().and_then(|l| l.share_state()) else {
            return false;
        };
        if ended {
            let _ = self.set_screen(None).await;
            return false;
        }
        if let Some(screen) = lock(&self.screen).as_mut() {
            screen.minimized = minimized;
        }
        true
    }

    fn send_signal(&self, kind: &str, sdp: String) -> Result<()> {
        let id = self.id();
        let signature = self
            .identity
            .sign(call_signal_message(&id, &sdp_fingerprints(&sdp)).as_bytes());
        let body = CallSignal {
            call_id: id,
            kind: kind.to_owned(),
            data: sdp,
            signature,
            from_device: String::new(),
        };
        self.outgoing
            .send(Envelope::new(types::CALL_SIGNAL, body))
            .map_err(|_| anyhow!("chat connection closed"))
    }

    /// The call is answered (or moved): the caller offers.
    pub async fn answered(self: &Arc<Self>, call: Call) {
        let fresh = lock(&self.call).callee_device != call.callee_device
            || lock(&self.call).caller_device != call.caller_device;
        *lock(&self.call) = call;
        if fresh && let Some(old) = self.link.lock().await.take() {
            self.pictures.close();
            old.close().await;
        }
        if !self.i_called() {
            return;
        }
        let result = async {
            let link = self.link().await?;
            let offer = link.pc.create_offer(None).await?;
            let sdp = gathered(&link.pc, offer, Layout::Call).await?;
            self.send_signal("offer", sdp)
        }
        .await;
        if let Err(e) = result {
            let _ = self.events.send(Event::Failed(format!("{e:#}")));
        }
    }

    /// The other device's description: checked against its key first.
    pub async fn signal(self: &Arc<Self>, signal: CallSignal) {
        let result = async {
            if signal.kind == "candidate" {
                return Ok(());
            }
            let peer = self.peer_key();
            farwing_protocol::crypto::verify(
                &peer,
                call_signal_message(&signal.call_id, &sdp_fingerprints(&signal.data)).as_bytes(),
                &signal.signature,
            )
            .map_err(|_| anyhow!("{}", crate::i18n::t().voice.call_unverified))?;
            let link = self.link().await?;
            let pc = &link.pc;
            match signal.kind.as_str() {
                "offer" => {
                    pc.set_remote_description(RTCSessionDescription::offer(signal.data)?)
                        .await?;
                    let answer = pc.create_answer(None).await?;
                    let sdp = gathered(pc, answer, Layout::Call).await?;
                    self.send_signal("answer", sdp)?;
                }
                "answer" => {
                    pc.set_remote_description(RTCSessionDescription::answer(signal.data)?)
                        .await?;
                }
                other => bail!("unknown call signal {other}"),
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %format!("{e:#}"), "call signal refused");
            let _ = self.events.send(Event::Failed(format!("{e:#}")));
        }
    }

    pub async fn hang_up(&self) {
        let id = self.id();
        let _ = self
            .client
            .account()
            .chat(
                Method::POST,
                &format!("/api/v2/chat/calls/{id}/hangup"),
                None,
            )
            .await;
    }

    pub async fn close(&self) {
        self.engine.set_track(None);
        self.pictures.close();
        if let Some(link) = self.link.lock().await.take() {
            link.close().await;
        }
        self.engine.close().await;
    }
}
