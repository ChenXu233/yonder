//! Track layout and lifetime shared by channel and call publication.
use super::session::Backend;
use crate::media::camera::{Camera, Spec};
pub use crate::media::publish::video::Quality;
use crate::media::publish::{
    format::{Codec, Negotiated},
    parameters::Bounds,
    recovery::TrackFeedback,
    sending::{self as media, Cipher, Owner, Sending, Timeline},
    video::{CAM_HI, CAM_LO, SCREEN_720, ShareControl, VideoSlot, camera_loop, screen_loop},
};
use crate::session::controller::connection::{ConnectionPeer, ServiceClient};
use anyhow::{Context, Result};
use farwing_net::{
    rtc::voice::publish::{self, Layout, opus_track},
    send::{Transport, VideoTrack},
};
use farwing_protocol::chat::{VoiceScreen, track};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::rtp_transceiver::rtp_sender::RTCRtpSender;
use webrtc::track::track_local::TrackLocal;
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;

/// The connection's sending: it may use up to this (a 1080p60 share, its
/// 720p copy and a camera).
const BOUNDS: Bounds = Bounds {
    reservation: 300_000,
    maximum: 14_000_000,
    initial: 2_500_000,
    probe: 8_000_000,
};
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The camera for a voice channel: `id`'s (the first one that opens if
/// unset or gone), 720p30 when it has it.
pub fn camera_spec(
    cameras: &[Camera],
    id: Option<&str>,
    default_spec: impl FnOnce(&Camera) -> Result<Spec>,
) -> Result<Spec> {
    let chosen = id
        .and_then(|id| {
            cameras
                .iter()
                .find(|c| c.id == id && c.unavailable.is_none())
        })
        .or_else(|| cameras.iter().find(|c| c.unavailable.is_none()))
        .context(crate::i18n::t().voice.no_camera)?;
    let spec = default_spec(chosen)?;
    let p720 = chosen
        .modes
        .iter()
        .filter(|m| m.width == 1280 && m.height == 720 && m.fps() >= 30)
        .max_by_key(|m| m.fps());
    Ok(match p720 {
        Some(mode) => Spec::new(chosen, *mode, spec.color, spec.adapter),
        None => spec,
    })
}

/// The uplink sends while it is open.
#[derive(Clone)]
struct UplinkOwner(CancellationToken);

impl Owner for UplinkOwner {
    fn requested(&self) -> bool {
        !self.0.is_cancelled()
    }
    fn fail(&self, message: farwing_net::send::SendError) {
        tracing::warn!(%message, "voice picture stream failed");
    }
    fn frame(&self) {}
}

/// A capture thread and how to stop it.
struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            std::thread::spawn(move || {
                let _ = thread.join();
            });
        }
    }
}

/// A running share.
struct Share<B: Backend> {
    worker: Worker,
    control: Arc<ShareControl>,
    shown: B::Shown,
    sound: Option<B::Sound>,
}

pub struct ChatUplink<B: Backend> {
    backend: B,
    pub pc: Arc<RTCPeerConnection>,
    /// The microphone's and the share's sound tracks (the voice engine and
    /// the share's sound write them).
    pub mic: Arc<TrackLocalStaticRTP>,
    pub mic_sender: Arc<RTCRtpSender>,
    pub screen_audio: Arc<TrackLocalStaticRTP>,
    slots: Vec<Arc<VideoSlot<B>>>,
    camera: Mutex<Option<Worker>>,
    screen: Mutex<Option<Share<B>>>,
    /// Seals the share's sound in an end-to-end channel.
    cipher: Option<Cipher>,
    cancel: CancellationToken,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Told of each connection state (the connection has one handler,
    /// the transport's).
    on_state: Arc<Mutex<Option<StateHook>>>,
}

type StateHook = Box<dyn Fn(RTCPeerConnectionState) + Send + Sync>;

impl<B: Backend> ChatUplink<B> {
    /// The connection with all its tracks (pictures start later); not yet
    /// offered.
    pub async fn new(
        backend: B,
        ice_servers: Vec<RTCIceServer>,
        cipher: Option<Cipher>,
        layout: Layout,
    ) -> Result<Self> {
        let cancel = CancellationToken::new();
        let owner = cancel.clone();
        let transport = Transport::for_owner(
            Arc::new(move || !owner.is_cancelled()),
            cancel.clone(),
            BOUNDS,
            backend.send_config(),
        );
        let pc = publish::open(
            &transport,
            ice_servers,
            <<B::Client as ServiceClient>::Peer as ConnectionPeer>::network()
                .load()
                .aggressive_punching,
            layout,
        )
        .await?;
        let mic = opus_track(track::MIC);
        let mic_sender = pc
            .add_transceiver_from_track(
                mic.clone() as Arc<dyn TrackLocal + Send + Sync>,
                Some(layout.section()),
            )
            .await?
            .sender()
            .await;
        let mut tasks = Vec::new();
        let mut slots = Vec::new();
        for (index, kind) in layout.pictures().iter().copied().enumerate() {
            let video = Arc::new(VideoTrack::named(
                kind,
                Codec::H264,
                Arc::new(Negotiated::deferred()),
            ));
            let slot_transport = if index == 0 {
                transport.clone()
            } else {
                transport.fork(index)
            };
            let sender = pc
                .add_transceiver_from_track(
                    video.clone() as Arc<dyn TrackLocal + Send + Sync>,
                    Some(layout.section()),
                )
                .await?
                .sender()
                .await;
            for encoding in &sender.get_parameters().await.encodings {
                slot_transport.register_ssrc(encoding.ssrc);
            }
            let timeline = Timeline::new();
            let keyframe = Arc::new(AtomicBool::new(true));
            let (frames_tx, frames) = mpsc::channel(1);
            let owner = UplinkOwner(cancel.clone());
            tasks.push(media::spawn_reports(
                index,
                &timeline,
                sender.clone(),
                Arc::downgrade(&pc),
                cancel.clone(),
                owner.clone(),
                Arc::new(AtomicBool::new(true)),
            ));
            let track_feedback = Arc::new(TrackFeedback::default());
            tasks.push(media::spawn_feedback(
                index,
                sender.clone(),
                slot_transport.clone(),
                cancel.clone(),
                Arc::default(),
                track_feedback.clone(),
                keyframe.clone(),
            ));
            tasks.push(media::spawn_sending(
                Sending {
                    index,
                    capture_index: 0,
                    timeline: timeline.clone(),
                    track: video,
                    extension_sender: sender.clone(),
                    sending_formats: Arc::new(Negotiated::deferred()),
                    sending_keyframe: keyframe.clone(),
                    transport: slot_transport.clone(),
                    send_handle: owner,
                    sent_feedback: track_feedback,
                    send_cancel: cancel.clone(),
                    sent_first_frame: Arc::new(AtomicBool::new(false)),
                    worker_started: Instant::now(),
                    encrypt: cipher.clone().map(media::seal_frame),
                },
                frames,
            ));
            let repairs = slot_transport.clone();
            tasks.push(tokio::spawn(async move { repairs.repairs().await }));
            let fec = slot_transport.clone();
            tasks.push(tokio::spawn(async move { fec.fec_worker().await }));
            slots.push(Arc::new(VideoSlot::new(
                backend.clone(),
                kind,
                frames_tx,
                keyframe,
                slot_transport,
                timeline,
            )));
        }
        // Nothing is shown yet.
        for slot in &slots {
            slot.activate(None);
        }
        let screen_audio = opus_track(track::SCREEN_AUDIO);
        pc.add_transceiver_from_track(
            screen_audio.clone() as Arc<dyn TrackLocal + Send + Sync>,
            Some(layout.section()),
        )
        .await?;
        let on_state: Arc<Mutex<Option<StateHook>>> = Arc::default();
        let hook = Arc::clone(&on_state);
        farwing_net::rtc::uplink::bind(
            &pc,
            &mic_sender,
            &transport,
            move |state| {
                if let Some(hook) = lock(&hook).as_ref() {
                    hook(state);
                }
            },
            |_, _| {},
        );
        let control = transport.clone();
        tasks.push(tokio::spawn(async move { control.control().await }));
        let probes = transport.clone();
        tasks.push(tokio::spawn(async move { probes.probes().await }));
        tasks.push(farwing_net::send::spawn_connection_feedback(
            &mic_sender,
            transport,
            cancel.clone(),
            None,
        ));
        Ok(Self {
            backend,
            pc,
            mic,
            mic_sender,
            screen_audio,
            slots,
            camera: Mutex::new(None),
            screen: Mutex::new(None),
            cipher,
            cancel,
            tasks: Mutex::new(tasks),
            on_state,
        })
    }

    /// `hook` is told of each connection state from now on.
    pub(super) fn on_state(&self, hook: impl Fn(RTCPeerConnectionState) + Send + Sync + 'static) {
        *lock(&self.on_state) = Some(Box::new(hook));
    }

    fn slot(&self, kind: &str) -> Option<Arc<VideoSlot<B>>> {
        self.slots.iter().find(|s| s.kind == kind).cloned()
    }

    fn pause(&self, kind: &str) {
        if let Some(slot) = self.slot(kind) {
            slot.activate(None);
            slot.show_here(false);
        }
    }

    /// This device's own camera (`cam_hi`) or share (`screen`) as sent.
    pub(super) fn own_picture(&self, kind: &str) -> Option<B::Picture> {
        self.slot(kind)?.own_picture()
    }

    pub(super) async fn mids(&self) -> Vec<(String, String)> {
        publish::mids(&self.pc).await
    }

    pub(super) fn camera_on(&self) -> bool {
        lock(&self.camera).is_some()
    }

    /// Starts sending the camera (`spec`), both encodings.
    pub(super) fn start_camera(&self, spec: crate::media::camera::Spec) {
        let Some(hi) = self.slot(track::CAM_HI) else {
            return;
        };
        let lo = self.slot(track::CAM_LO);
        hi.keyframe.store(true, Ordering::Release);
        hi.activate(Some(CAM_HI.2));
        hi.show_here(true);
        if let Some(lo) = &lo {
            lo.keyframe.store(true, Ordering::Release);
            lo.activate(Some(CAM_LO.2));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("voice-camera".into())
            .spawn(move || {
                if let Err(e) = camera_loop(&spec, &hi, lo.as_deref(), &flag) {
                    tracing::warn!(error = %format!("{e:#}"), "voice camera stopped");
                }
            })
            .ok();
        if let Some(old) = lock(&self.camera).replace(Worker { stop, thread }) {
            old.stop();
        }
    }

    pub(super) fn stop_camera(&self) {
        if let Some(worker) = lock(&self.camera).take() {
            worker.stop();
            self.pause(track::CAM_HI);
            self.pause(track::CAM_LO);
        }
    }

    /// Reuse a running capture for quality or audio changes on the same source.
    pub(super) fn set_share(
        &self,
        share: Option<(B::Shown, Quality, bool)>,
    ) -> Option<VoiceScreen> {
        let Some((shown, quality, audio)) = share else {
            self.stop_screen();
            return None;
        };
        let audio = if self.shown().as_ref() == Some(&shown) {
            self.set_quality(quality);
            self.set_sound(audio)
        } else {
            self.start_screen(shown.clone(), quality, audio)
        };
        Some(VoiceScreen {
            quality: quality.name().to_owned(),
            audio,
            whole: self.backend.whole_screen(&shown),
            minimized: false,
        })
    }

    /// What is shared now.
    fn shown(&self) -> Option<B::Shown> {
        lock(&self.screen).as_ref().map(|s| s.shown.clone())
    }

    /// Starts sharing `shown` at `quality`, with its sound or not; true
    /// when the sound started too.
    fn start_screen(&self, shown: B::Shown, quality: Quality, audio: bool) -> bool {
        let Some(main) = self.slot(track::SCREEN) else {
            return false;
        };
        let copy = self.slot(track::SCREEN_720);
        main.keyframe.store(true, Ordering::Release);
        main.activate(Some(quality.shape().2));
        main.show_here(true);
        let control = Arc::new(ShareControl {
            quality: Mutex::new(quality),
            copy: AtomicBool::new(false),
            minimized: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, shared, what) = (stop.clone(), control.clone(), shown.clone());
        let thread = std::thread::Builder::new()
            .name("voice-screen".into())
            .spawn(move || {
                if let Err(e) = screen_loop(&what, &main, copy.as_deref(), &shared, &flag) {
                    tracing::warn!(error = %format!("{e:#}"), "voice screen share stopped");
                }
                shared.ended.store(true, Ordering::Release);
            })
            .ok();
        let sound = audio.then(|| self.start_sound(&shown)).flatten();
        let with_sound = sound.is_some();
        let share = Share {
            worker: Worker { stop, thread },
            control,
            shown,
            sound,
        };
        if let Some(old) = lock(&self.screen).replace(share) {
            old.worker.stop();
        }
        with_sound
    }

    /// The share's sound on or off while sharing; true when it is on.
    fn set_sound(&self, audio: bool) -> bool {
        let shown = match lock(&self.screen).as_ref() {
            Some(share) if share.sound.is_some() == audio => return audio,
            Some(share) => share.shown.clone(),
            None => return false,
        };
        let sound = audio.then(|| self.start_sound(&shown)).flatten();
        let on = sound.is_some();
        if let Some(share) = lock(&self.screen).as_mut() {
            share.sound = sound;
        }
        on
    }

    fn start_sound(&self, shown: &B::Shown) -> Option<B::Sound> {
        self.backend
            .start_sound(Arc::clone(&self.screen_audio), self.cipher.clone(), shown)
            .inspect_err(
                |e| tracing::warn!(error = %format!("{e:#}"), "voice share sound not started"),
            )
            .ok()
    }

    fn stop_screen(&self) {
        if let Some(share) = lock(&self.screen).take() {
            share.worker.stop();
            self.pause(track::SCREEN);
            self.pause(track::SCREEN_720);
        }
    }

    /// The share as the capture last saw it: (minimized, ended).
    pub(super) fn share_state(&self) -> Option<(bool, bool)> {
        lock(&self.screen).as_ref().map(|s| {
            (
                s.control.minimized.load(Ordering::Acquire),
                s.control.ended.load(Ordering::Acquire),
            )
        })
    }

    /// The share's quality, changed while sharing (same encoder, new rate).
    fn set_quality(&self, quality: Quality) {
        if let Some(share) = lock(&self.screen).as_ref() {
            *lock(&share.control.quality) = quality;
            if let Some(main) = self.slot(track::SCREEN) {
                main.activate(Some(quality.shape().2));
            }
        }
    }

    /// Someone watches the share's 720p30 copy (`voice.demand`).
    pub(super) fn set_copy(&self, watched: bool) {
        if let Some(share) = lock(&self.screen).as_ref() {
            if share.control.copy.swap(watched, Ordering::AcqRel) != watched
                && let Some(copy) = self.slot(track::SCREEN_720)
            {
                copy.keyframe.store(true, Ordering::Release);
                copy.activate(watched.then_some(SCREEN_720.2));
            }
        }
    }

    pub async fn close(&self) {
        self.stop_camera();
        self.stop_screen();
        self.cancel.cancel();
        for task in lock(&self.tasks).drain(..) {
            task.abort();
        }
        let _ = self.pc.close().await;
    }
}

#[cfg(test)]
#[test]
fn requested_voice_camera_prefers_720p_then_uses_the_local_default() -> Result<()> {
    use crate::media::camera::{Color, Mode, PixelFormat};
    let high = Mode {
        width: 1920,
        height: 1080,
        fps_numerator: 30,
        fps_denominator: 1,
        format: PixelFormat::Nv12,
    };
    let medium = Mode {
        width: 1280,
        height: 720,
        ..high
    };
    let fast = Mode {
        fps_numerator: 60,
        ..medium
    };
    let camera = |id: &str, modes: Vec<Mode>| Camera {
        id: id.into(),
        name: id.into(),
        modes,
        unavailable: None,
        controls: Vec::new(),
    };
    let cameras = [
        camera("desk", vec![high]),
        camera("lens", vec![medium, fast, high]),
    ];
    let defaults = |camera: &Camera| Ok(Spec::new(camera, high, Color::default(), 8));
    let chosen = camera_spec(&cameras, Some("lens"), defaults)?;
    assert_eq!(chosen.mode, fast);
    assert_eq!(chosen.adapter, 8);
    let fallback = camera_spec(&cameras, Some("absent"), defaults)?;
    assert_eq!(fallback.camera, "desk");
    assert_eq!(fallback.mode, high);
    assert!(camera_spec(&[], None, defaults).is_err());
    Ok(())
}
