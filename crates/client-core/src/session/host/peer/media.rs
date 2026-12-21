//! Capture ownership and cancellation for one authorized desktop stream.
mod capture_worker;
use crate::features::host::{input, lock, screens::Published};
use crate::i18n::t;
use crate::media::encoding::Encoded;
use crate::media::publish::{
    format::Negotiated,
    recovery::{Inbox, TrackFeedback},
    sending::{Owner, Sending, Timeline, spawn_feedback, spawn_reports, spawn_sending},
};
use crate::media::{
    capture,
    publish::{ActiveEncoding, VideoConfig, encode_group::Registry},
};
use anyhow::Result;
use capture_worker::capture_loop;
use farwing_net::send::{SendError, Transport, VideoTrack, hevc::PayloadError};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use webrtc::{peer_connection::RTCPeerConnection, rtp_transceiver::rtp_sender::RTCRtpSender};

pub trait Access: input::Access + Clone {
    type Activity;
    fn activity(&self) -> Self::Activity;
    fn frame(&self);
    fn fail_stream(&self, message: String);
    fn encoder(
        &self,
        implementation: i32,
        maximum: (u32, u32),
        source: &capture::Source,
        name: &str,
    );
    fn video(&self, encoding: Option<ActiveEncoding>);
    fn remembered_bandwidth(&self, route: &str) -> Option<u32>;
    fn set_virtual_hdr(&self, identity: &str, enabled: bool) -> Result<bool>;
    fn registry(&self) -> &Arc<Registry>;
    fn wake_forwarding(&self);
}

#[derive(Clone)]
struct TrackOwner<A>(A);

impl<A: Access> Owner for TrackOwner<A> {
    fn requested(&self) -> bool {
        self.0.requested()
    }

    fn fail(&self, error: SendError) {
        let text = &t().features;
        let message = match error {
            SendError::Packetize(error) => {
                let reason = match error.downcast_ref::<PayloadError>() {
                    Some(PayloadError::TooSmall) => text.host_hevc_payload_too_small,
                    Some(PayloadError::InvalidHeader) => text.host_hevc_nal_header_invalid,
                    Some(PayloadError::PacketType) => text.host_hevc_rtp_packet_type,
                    Some(PayloadError::NoNal) => text.host_hevc_no_nal,
                    None => &error.to_string(),
                };
                (text.peer_packetize_failed)(reason)
            }
            SendError::Write(error) => (text.peer_send_failed)(&error.to_string()),
        };
        self.0.fail_stream(message);
    }

    fn frame(&self) {
        self.0.frame();
    }
}

pub struct Worker {
    cancel: CancellationToken,
    source_missing: Arc<AtomicBool>,
    first_frame: Arc<AtomicBool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    capture: Option<std::thread::JoinHandle<()>>,
}
impl Worker {
    pub fn spawn(
        index: usize,
        capture_index: u16,
        timeline: Arc<Timeline>,
        connection: Arc<RTCPeerConnection>,
        track: Arc<VideoTrack>,
        sender: Arc<RTCRtpSender>,
        source: capture::Source,
        handle: impl Access,
        cancel: CancellationToken,
        connected: Arc<AtomicBool>,
        business_ready: Arc<super::channels::Ready>,
        config: Arc<Mutex<VideoConfig>>,
        negotiated: Arc<Negotiated>,
        transport: Transport,
        publication: tokio::sync::watch::Sender<Published>,
        pointer: Arc<Mutex<Option<capture::Snapshot>>>,
        recovery: Arc<Inbox>,
        forwarded: Arc<crate::features::host::forwarding::Flags>,
    ) -> Result<Self> {
        let worker_started = Instant::now();
        let track_feedback = Arc::new(TrackFeedback::default());
        let sent_feedback = track_feedback.clone();
        let keyframe = Arc::new(AtomicBool::new(true));
        let capture_clock = timeline.started;
        let reports = spawn_reports(
            index,
            &timeline,
            sender.clone(),
            Arc::downgrade(&connection),
            cancel.clone(),
            TrackOwner(handle.clone()),
            connected.clone(),
        );
        let feedback = spawn_feedback(
            index,
            sender.clone(),
            transport.clone(),
            cancel.clone(),
            recovery,
            track_feedback.clone(),
            keyframe.clone(),
        );
        // A frame must be consumed before capturing another. There is no historical frame backlog.
        let (frames_tx, frames) = mpsc::channel::<Encoded>(1);
        let owner_cancel = cancel.clone();
        let owner_handle = handle.clone();
        let owner_keyframe = keyframe.clone();
        let owner_transport = transport.clone();
        let failed_publication = publication.clone();
        let sending_formats = negotiated.clone();
        let sending_keyframe = keyframe.clone();
        let source_missing = Arc::new(AtomicBool::new(false));
        let missing = source_missing.clone();
        let capture = std::thread::Builder::new()
            .name("host-video".into())
            .spawn(move || {
                let result = capture_loop(
                    source,
                    owner_handle.clone(),
                    owner_cancel.clone(),
                    connected,
                    business_ready,
                    config,
                    owner_keyframe,
                    frames_tx,
                    capture_clock,
                    owner_transport,
                    negotiated,
                    publication,
                    pointer.clone(),
                    track_feedback,
                    forwarded,
                    index,
                );
                *lock(&pointer) = None;
                if let Err(error) = result {
                    if owner_cancel.is_cancelled() || !owner_handle.requested() {
                        return;
                    }
                    missing.store(error.is::<capture::SourceGone>(), Ordering::Release);
                    let message = (t().features.peer_capture_stopped)(&format!("{error:#}"));
                    failed_publication.send_modify(|state| {
                        state.capturing = false;
                        state.visible = false;
                        state.encoder = None;
                    });
                    owner_handle.video(None);
                    owner_handle.fail_stream(message);
                    owner_cancel.cancel();
                }
            })
            .map_err(|e| {
                cancel.cancel();
                e
            })?;
        let send_cancel = cancel.clone();
        let send_handle = TrackOwner(handle);
        let first_frame = Arc::new(AtomicBool::new(false));
        let sent_first_frame = first_frame.clone();
        let sending = spawn_sending(
            Sending {
                index,
                capture_index,
                timeline,
                track,
                extension_sender: sender.clone(),
                sending_formats,
                sending_keyframe,
                transport,
                send_handle,
                sent_feedback,
                send_cancel,
                sent_first_frame,
                worker_started,
                encrypt: None,
            },
            frames,
        );

        Ok(Self {
            cancel,
            source_missing,
            first_frame,
            tasks: vec![reports, feedback, sending],
            capture: Some(capture),
        })
    }
    pub async fn close(mut self) {
        self.cancel.cancel();
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
        if let Some(owner) = self.capture.take() {
            let _ = tokio::task::spawn_blocking(move || owner.join()).await;
        }
    }
    pub fn source_missing(&self) -> bool {
        self.source_missing.load(Ordering::Acquire)
    }
    pub fn has_frame(&self) -> bool {
        self.first_frame.load(Ordering::Acquire) && !self.ended()
    }
    pub fn ended(&self) -> bool {
        self.cancel.is_cancelled()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.cancel();
        for task in &self.tasks {
            task.abort();
        }
        if let Some(owner) = self.capture.take() {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn_blocking(move || {
                    let _ = owner.join();
                });
            } else {
                let _ = owner.join();
            }
        }
    }
}
