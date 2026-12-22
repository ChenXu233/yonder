//! Multi-track video subscription, screen switching and picture-in-picture.
//!
//! Built on public `VideoRegistry<PerformanceMonitor>` / `VideoSource` sinks:
//! each main or PiP attachment gets its own `UnboundedSender` channel so it can
//! be removed from `VideoSource.sinks` by `same_channel` without touching other
//! sinks (such as the other view's sink or PiP on the same track).
//!
//! Performance model:
//! - `InitialVideo.counters` is one shared `Arc<ReceiverCounters>` for main view
//!   across every switch (UI calls `rendered()` once per shown frame).
//! - `InitialVideo.performance` is the session `PerformanceMonitor`; its
//!   `snapshot()` follows the active track selected via `set_active_video_track`.
//! - Decoder workers record decoded frames and present-stage drops on each
//!   track's own monitor (`source.performance`), and `Latest::set_on_take`
//!   forwards UI-presented frame timings to the current main track monitor, so
//!   host `ReceiverStats` and HUD readouts stay accurate on every track.

use crate::net::ReceiverCounters;
use crate::video_output::{EpochGuard, Latest};
use crate::video_receive::{self, BridgeParams};
use farwing_client_core::diagnostics::performance::{PerformanceMonitor, RenderedFrameTiming};
use farwing_client_core::features::stream_control::controller::handle::StreamControlHandle;
use farwing_client_core::media::VideoCodec;
use farwing_client_core::session::controller::forward::Forwarding;
use farwing_client_core::session::controller::peer::SessionPeer;
use farwing_client_core::session::controller::statistics::VideoTrackRegistry;
use farwing_client_core::session::controller::video::video_format;
use farwing_net::rtc::VideoFrameSink;
use farwing_net::rtc::receive::VideoSource;
use farwing_net::rtcp_timing::RtcpTiming;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug)]
pub struct InitialTrack {
    pub ssrc: u32,
    pub track_index: i32,
    pub codec: VideoCodec,
    pub screen_id: i32,
}

pub struct InitialVideo {
    pub video: crate::video_output::Receiver,
    pub counters: std::sync::Arc<crate::net::ReceiverCounters>,
    pub performance: PerformanceMonitor,
}

struct Attachment {
    track_index: i32,
    source: Option<Arc<VideoSource<PerformanceMonitor>>>,
    raw_tx: mpsc::UnboundedSender<farwing_net::rtc::EncodedVideoFrame>,
    stop: CancellationToken,
}

struct MainSlot {
    screen_id: Option<i32>,
    track_index: Option<i32>,
    active: Option<Attachment>,
    initial_sender: Option<mpsc::UnboundedSender<farwing_net::rtc::EncodedVideoFrame>>,
}

#[derive(Default)]
struct PipSlot {
    screen_id: Option<i32>,
    active: Option<Attachment>,
}

struct ManagerInner {
    handle: StreamControlHandle,
    tracks: VideoTrackRegistry,
    rtc_timing: RtcpTiming,
    session_performance: PerformanceMonitor,
    rtc_connection: Arc<webrtc::peer_connection::RTCPeerConnection>,
    forwarding: Arc<Forwarding>,
    display: (u32, u32),
    default_codec: VideoCodec,
    allow_10bit: bool,
    lossless444: bool,
    counters: Arc<ReceiverCounters>,
    pip_counters: Arc<ReceiverCounters>,
    main_latest: Arc<Latest>,
    main_guard: Arc<EpochGuard>,
    pip_latest: Arc<Latest>,
    pip_guard: Arc<EpochGuard>,
    main_slot: Mutex<MainSlot>,
    pip_slot: Mutex<PipSlot>,
    main_gen: AtomicU64,
    pip_gen: AtomicU64,
    session_stop: CancellationToken,
    shutdown: AtomicBool,
}

impl ManagerInner {
    fn main_track_index(&self) -> Option<i32> {
        self.main_slot.lock().unwrap().track_index
    }

    fn pip_track_index(&self) -> Option<i32> {
        self.pip_slot
            .lock()
            .unwrap()
            .active
            .as_ref()
            .map(|a| a.track_index)
    }

    async fn request_keyframe(&self, media_ssrc: u32) {
        if media_ssrc == 0 || self.shutdown.load(Ordering::Acquire) {
            return;
        }
        // Mirror SessionPeer::request_keyframe: forwarded target plus direct PLI.
        let forwarded = self
            .tracks
            .all()
            .into_iter()
            .find(|source| source.metadata.ssrc == media_ssrc)
            .and_then(|source| self.forwarding.keyframe_target(source.index));
        if let Some((connection, ssrc)) = forwarded {
            let _ = farwing_net::rtc::send_picture_loss_indication(&connection, ssrc).await;
        }
        let _ =
            farwing_net::rtc::send_picture_loss_indication(&self.rtc_connection, media_ssrc).await;
    }

    fn select_video_statistics(&self, track_index: i32) {
        if let Some(track) = self.tracks.get(track_index) {
            self.rtc_timing.select_video(track.metadata.ssrc);
        }
        if let Ok(index) = u64::try_from(track_index) {
            self.session_performance.set_active_video_track(index);
        }
    }

    fn select_video_stream(&self, codec: VideoCodec, track_index: i32) {
        self.select_video_statistics(track_index);
        self.handle.set_video_stream(codec, track_index);
        self.handle.select_viewed_video_track(track_index);
    }
}

fn sink_matches(
    sink: &VideoFrameSink,
    tx: &mpsc::UnboundedSender<farwing_net::rtc::EncodedVideoFrame>,
) -> bool {
    match sink {
        VideoFrameSink::Async(s) => s.same_channel(tx),
        VideoFrameSink::Unbounded { sender, .. } => sender.same_channel(tx),
    }
}

#[derive(Clone)]
pub struct VideoTrackManager {
    inner: Arc<ManagerInner>,
}

impl VideoTrackManager {
    /// Create the manager and the initial main-view receiver.
    ///
    /// Pass `initial_frame_sink()` into `connection.start_video(initial.ssrc,
    /// sink, None)` so the forwarder's initial sink is our channel,
    /// `forwarder.start()` and native audio start still run, and keyframe is
    /// requested. The manager does not add a second sink to the initial track.
    pub fn new(
        peer: &SessionPeer,
        handle: StreamControlHandle,
        display: (u32, u32),
        initial: InitialTrack,
        allow_10bit: bool,
        lossless444: bool,
    ) -> (Self, InitialVideo) {
        let tracks = peer.video_tracks();
        let session_performance = peer.performance_monitor();
        let session_stop = CancellationToken::new();
        let main_guard = Arc::new(EpochGuard::new());
        let pip_guard = Arc::new(EpochGuard::new());
        let (main_latest, main_receiver) = crate::video_output::channel();
        let (pip_latest, _pip_weak) = crate::video_output::channel();
        let counters = Arc::new(ReceiverCounters::default());
        let pip_counters = Arc::new(ReceiverCounters::default());

        let (init_tx, init_rx) = mpsc::unbounded_channel();
        let init_stop = session_stop.child_token();
        let init_source = tracks.get(initial.track_index);
        let init_perf = init_source
            .as_ref()
            .map(|s| s.performance.clone())
            .unwrap_or_else(|| {
                session_performance.for_video_track(u64::try_from(initial.track_index).unwrap_or(0))
            });
        let topology_handle = handle.clone();
        let initial_screen = initial.screen_id;
        let present_cb: Arc<dyn Fn(Instant) + Send + Sync> = Arc::new(move |at: Instant| {
            topology_handle.topology_frame_presented(initial_screen, at);
        });
        let _initial_task = video_receive::spawn_bridge(
            init_rx,
            BridgeParams {
                latest: main_latest.clone(),
                display,
                default_codec: initial.codec,
                counters: counters.clone(),
                performance: init_perf,
                allow_10bit,
                lossless444,
                connection: Some(peer.rtc.core().connection.clone()),
                payload_type: init_source.as_ref().map(|s| s.metadata.payload_type),
                epoch_guard: Some(main_guard.clone()),
                present_cb: Some(present_cb),
                stop: init_stop.clone(),
            },
        );

        let inner = Arc::new(ManagerInner {
            handle: handle.clone(),
            tracks: tracks.clone(),
            rtc_timing: peer.rtc.rtcp_timing().clone(),
            session_performance: session_performance.clone(),
            rtc_connection: peer.rtc.core().connection.clone(),
            forwarding: peer.forwarding_context().0,
            display,
            default_codec: initial.codec,
            allow_10bit,
            lossless444,
            counters: counters.clone(),
            pip_counters,
            main_latest: main_latest.clone(),
            main_guard,
            pip_latest,
            pip_guard,
            main_slot: Mutex::new(MainSlot {
                screen_id: Some(initial.screen_id),
                track_index: Some(initial.track_index),
                active: Some(Attachment {
                    track_index: initial.track_index,
                    source: init_source,
                    raw_tx: init_tx.clone(),
                    stop: init_stop,
                }),
                initial_sender: Some(init_tx),
            }),
            pip_slot: Mutex::new(PipSlot::default()),
            main_gen: AtomicU64::new(1),
            pip_gen: AtomicU64::new(1),
            session_stop,
            shutdown: AtomicBool::new(false),
        });

        inner.handle.set_viewing_enabled(true);
        inner.select_video_statistics(initial.track_index);

        // Attribute UI-presented frames to the active main track's monitor so
        // render FPS/latency land on the track `snapshot()` currently resolves.
        let weak_inner = Arc::downgrade(&inner);
        main_latest.set_on_take(Some(Arc::new(
            move |presented: &crate::video_output::Frame| {
                let Some(inner) = weak_inner.upgrade() else {
                    return;
                };
                if inner.shutdown.load(Ordering::Acquire) {
                    return;
                }
                let Some(track_index) = inner.main_track_index() else {
                    return;
                };
                let Some(timing) = presented.timing.as_ref() else {
                    return;
                };
                let perf = inner
                    .tracks
                    .get(track_index)
                    .map(|s| s.performance.clone())
                    .unwrap_or_else(|| {
                        inner
                            .session_performance
                            .for_video_track(u64::try_from(track_index).unwrap_or(0))
                    });
                let now = Instant::now();
                perf.record_rendered_frame(RenderedFrameTiming {
                    is_new_picture: Some(true),
                    width: presented.image.size[0] as u32,
                    height: presented.image.size[1] as u32,
                    decoded_at: timing.decoded,
                    local: now.saturating_duration_since(timing.converted),
                    assembly: timing.submitted.saturating_duration_since(timing.assembled),
                    input_queue: Duration::ZERO,
                    decode_pipeline: timing.decoded.saturating_duration_since(timing.submitted),
                    surface_transfer: Duration::ZERO,
                    present_wait: Duration::ZERO,
                    render_queue: now.saturating_duration_since(timing.converted),
                    sender_capture_at: None,
                    sender_capture: None,
                    sender_encode: None,
                    sender_pacer: None,
                    sender_total: None,
                    transport: None,
                });
            },
        )));

        let manager = Self { inner };
        (
            manager,
            InitialVideo {
                video: main_receiver,
                counters,
                performance: session_performance,
            },
        )
    }

    pub fn initial_frame_sink(&self) -> VideoFrameSink {
        let slot = self.inner.main_slot.lock().unwrap();
        let sender = slot
            .initial_sender
            .clone()
            .or_else(|| slot.active.as_ref().map(|a| a.raw_tx.clone()))
            .expect("initial sender exists for manager lifetime");
        VideoFrameSink::Async(sender)
    }

    /// Non-blocking screen switch: spawns async switch on `crate::runtime()`.
    /// Returns Err immediately if `screen_id` is invalid or session shut down.
    pub fn switch_screen(&self, screen_id: i32) -> Result<(), String> {
        self.validate_screen(screen_id)?;
        let ticket = self
            .inner
            .main_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let mgr = self.clone();
        crate::runtime().spawn(async move {
            if let Err(error) = mgr.switch_impl(screen_id, ticket).await {
                log::debug!("screen switch to {screen_id} ended: {error}");
            }
        });
        Ok(())
    }

    pub async fn switch_screen_async(&self, screen_id: i32) -> Result<(), String> {
        self.validate_screen(screen_id)?;
        let ticket = self
            .inner
            .main_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.switch_impl(screen_id, ticket).await
    }

    pub fn current_screen(&self) -> Option<i32> {
        self.inner.main_slot.lock().unwrap().screen_id
    }

    pub fn current_track_index(&self) -> Option<i32> {
        self.inner.main_slot.lock().unwrap().track_index
    }

    pub fn pip_screen(&self) -> Option<i32> {
        self.inner.pip_slot.lock().unwrap().screen_id
    }

    pub fn pip_receiver(&self) -> Option<crate::video_output::Receiver> {
        if self.pip_screen().is_some() {
            Some(Arc::downgrade(&self.inner.pip_latest))
        } else {
            None
        }
    }

    pub fn set_pip_screen(&self, screen_id: Option<i32>) -> Result<(), String> {
        if let Some(id) = screen_id {
            self.validate_screen(id)?;
        }
        if self.inner.shutdown.load(Ordering::Acquire) {
            return if screen_id.is_none() {
                Ok(())
            } else {
                Err("会话已关闭".to_owned())
            };
        }
        {
            let slot = self.inner.pip_slot.lock().unwrap();
            if screen_id.is_some() && slot.screen_id == screen_id && slot.active.is_some() {
                return Ok(());
            }
        }

        let ticket = self
            .inner
            .pip_gen
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let old = {
            let mut slot = self.inner.pip_slot.lock().unwrap();
            slot.screen_id = screen_id;
            slot.active.take()
        };
        // Silence old PiP bridge/decoder immediately (sync, non-blocking).
        if let Some(att) = &old {
            att.stop.cancel();
        }
        self.inner.pip_guard.advance();

        let mgr = self.clone();
        crate::runtime().spawn(async move {
            if let Some(att) = old {
                mgr.detach_sink(att).await;
            }
            if let Some(id) = screen_id {
                if let Err(error) = mgr.pip_open_impl(id, ticket).await {
                    log::debug!("PiP open to {id} ended: {error}");
                }
            }
        });
        Ok(())
    }

    pub fn shutdown(&self) {
        if self.inner.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inner.session_stop.cancel();
        self.inner.main_gen.fetch_add(1, Ordering::AcqRel);
        self.inner.pip_gen.fetch_add(1, Ordering::AcqRel);
        self.inner.main_guard.advance();
        self.inner.pip_guard.advance();
        self.inner.main_latest.set_on_take(None);

        let (main_old, pip_old) = {
            let mut main = self.inner.main_slot.lock().unwrap();
            let mut pip = self.inner.pip_slot.lock().unwrap();
            main.screen_id = None;
            main.track_index = None;
            pip.screen_id = None;
            (main.active.take(), pip.active.take())
        };
        for att in main_old.iter().chain(pip_old.iter()) {
            att.stop.cancel();
        }
        let mgr = self.clone();
        crate::runtime().spawn(async move {
            if let Some(att) = main_old {
                mgr.detach_sink(att).await;
            }
            if let Some(att) = pip_old {
                mgr.detach_sink(att).await;
            }
        });
    }

    fn validate_screen(&self, screen_id: i32) -> Result<(), String> {
        if self.inner.shutdown.load(Ordering::Acquire) {
            return Err("会话已关闭".to_owned());
        }
        if !self
            .inner
            .handle
            .snapshot()
            .screens
            .iter()
            .any(|s| s.id == screen_id)
        {
            return Err(format!("屏幕 {screen_id} 不存在或已断开"));
        }
        Ok(())
    }

    fn ensure_gen(&self, pip: bool, ticket: u64) -> Result<(), String> {
        if self.inner.shutdown.load(Ordering::Acquire) {
            return Err("会话已关闭".to_owned());
        }
        let current = if pip {
            self.inner.pip_gen.load(Ordering::Acquire)
        } else {
            self.inner.main_gen.load(Ordering::Acquire)
        };
        if current != ticket {
            return Err(if pip {
                "画中画切换已被新的请求取消".to_owned()
            } else {
                "屏幕切换已被新的请求取消".to_owned()
            });
        }
        Ok(())
    }

    async fn wait_for_track(
        &self,
        screen_id: i32,
        after: Option<u64>,
        pip: bool,
        ticket: u64,
    ) -> Result<(i32, Arc<VideoSource<PerformanceMonitor>>), String> {
        let found = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                self.ensure_gen(pip, ticket)?;
                let snapshot = self.inner.handle.snapshot();
                let Some(screen) = snapshot.screens.iter().find(|s| s.id == screen_id) else {
                    return Err(format!("屏幕 {screen_id} 已断开"));
                };
                let generation_ok = after.is_none_or(|g| snapshot.screens_generation > g);
                if generation_ok && screen.video_track_index >= 0 {
                    if let Some(source) = self.inner.tracks.get(screen.video_track_index) {
                        return Ok((source.index, source));
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(30)) => {}
                    _ = self.inner.tracks.changed.notified() => {}
                }
            }
        })
        .await;
        match found {
            Ok(inner) => inner,
            Err(_) => Err(format!("等待屏幕 {screen_id} 的视频轨道超时")),
        }
    }

    /// Common track-ready + bridge attach flow for main and PiP.
    async fn prepare_attachment(
        &self,
        screen_id: i32,
        pip: bool,
        ticket: u64,
        latest: Arc<Latest>,
        guard: Arc<EpochGuard>,
        counters: Arc<ReceiverCounters>,
        present_cb: Option<Arc<dyn Fn(Instant) + Send + Sync>>,
    ) -> Result<(Attachment, Arc<VideoSource<PerformanceMonitor>>, VideoCodec), String> {
        let screen = {
            let snapshot = self.inner.handle.snapshot();
            snapshot
                .screens
                .iter()
                .find(|s| s.id == screen_id)
                .cloned()
                .ok_or_else(|| format!("屏幕 {screen_id} 不存在或已断开"))?
        };
        // Always start capture: Displays pre-assigns track indices even for
        // screens the host is not currently capturing. These calls await the
        // host's capture answer, so `after` is `None` below.
        let capture = if screen.display.is_camera() {
            self.inner.handle.open_camera(screen.id).await
        } else {
            self.inner.handle.set_screen_capture(screen.id, true).await
        };
        capture.map_err(|error| format!("开启画面采集失败：{error:#}"))?;

        let (track_index, source) = self.wait_for_track(screen_id, None, pip, ticket).await?;
        self.ensure_gen(pip, ticket)?;

        let track_codec = video_format(&source.metadata)
            .map(|(codec, _)| codec)
            .unwrap_or(self.inner.default_codec);
        let (raw_tx, raw_rx) = mpsc::unbounded_channel();
        let stop = self.inner.session_stop.child_token();
        let task = video_receive::spawn_bridge(
            raw_rx,
            BridgeParams {
                latest,
                display: self.inner.display,
                default_codec: track_codec,
                counters,
                performance: source.performance.clone(),
                allow_10bit: self.inner.allow_10bit,
                lossless444: self.inner.lossless444,
                connection: Some(self.inner.rtc_connection.clone()),
                payload_type: Some(source.metadata.payload_type),
                epoch_guard: Some(guard),
                present_cb,
                stop: stop.clone(),
            },
        );

        source.add_sink(VideoFrameSink::Async(raw_tx.clone())).await;
        source.start();
        if let Err(error) = self.ensure_gen(pip, ticket) {
            let mut sinks = source.sinks.lock().await;
            sinks.retain(|s| !sink_matches(s, &raw_tx));
            drop(sinks);
            stop.cancel();
            drop(task);
            drop(raw_tx);
            return Err(error);
        }

        Ok((
            Attachment {
                track_index,
                source: Some(source.clone()),
                raw_tx,
                stop,
            },
            source,
            track_codec,
        ))
    }

    async fn switch_impl(&self, screen_id: i32, ticket: u64) -> Result<(), String> {
        let topology_handle = self.inner.handle.clone();
        let present_cb: Arc<dyn Fn(Instant) + Send + Sync> =
            Arc::new(move |at: Instant| topology_handle.topology_frame_presented(screen_id, at));
        let (new_att, source, track_codec) = self
            .prepare_attachment(
                screen_id,
                false,
                ticket,
                self.inner.main_latest.clone(),
                self.inner.main_guard.clone(),
                self.inner.counters.clone(),
                Some(present_cb),
            )
            .await?;

        let new_track_index = new_att.track_index;
        let mut pending_new = Some(new_att);
        let swap_result: Result<Option<Attachment>, String> = {
            let mut slot = self.inner.main_slot.lock().unwrap();
            if let Err(error) = self.ensure_gen(false, ticket) {
                Err(error)
            } else {
                // Silence previous decoders at the exact commit point.
                self.inner.main_guard.advance();
                slot.screen_id = Some(screen_id);
                slot.track_index = Some(new_track_index);
                slot.initial_sender = None;
                Ok(std::mem::replace(&mut slot.active, pending_new.take()))
            }
        };

        let old = match swap_result {
            Ok(old) => old,
            Err(error) => {
                if let Some(unused) = pending_new.take() {
                    self.detach_sink(unused).await;
                }
                return Err(error);
            }
        };

        self.inner.select_video_stream(track_codec, new_track_index);
        self.inner.request_keyframe(source.metadata.ssrc).await;
        if let Some(old_att) = old {
            self.detach_sink(old_att).await;
        }
        Ok(())
    }

    async fn pip_open_impl(&self, screen_id: i32, ticket: u64) -> Result<(), String> {
        let (new_att, source, _codec) = self
            .prepare_attachment(
                screen_id,
                true,
                ticket,
                self.inner.pip_latest.clone(),
                self.inner.pip_guard.clone(),
                self.inner.pip_counters.clone(),
                None,
            )
            .await?;
        let mut pending_new = Some(new_att);
        let committed = {
            let mut slot = self.inner.pip_slot.lock().unwrap();
            if self.ensure_gen(true, ticket).is_ok() && slot.screen_id == Some(screen_id) {
                slot.active = pending_new.take();
                true
            } else {
                false
            }
        };
        if !committed {
            if let Some(unused) = pending_new.take() {
                self.detach_sink(unused).await;
            }
            return Err("画中画切换已被新的请求取消".to_owned());
        }
        self.inner.request_keyframe(source.metadata.ssrc).await;
        Ok(())
    }

    /// Remove only this attachment's sink from `source.sinks` via
    /// `same_channel`, stop its bridge/decoder, and pause the track if neither
    /// main nor PiP currently uses it.
    async fn detach_sink(&self, att: Attachment) {
        att.stop.cancel();
        let source = att
            .source
            .clone()
            .or_else(|| self.inner.tracks.get(att.track_index));
        if let Some(source) = source {
            {
                let mut sinks = source.sinks.lock().await;
                sinks.retain(|s| !sink_matches(s, &att.raw_tx));
            }
            let used_by_main = self.inner.main_track_index() == Some(att.track_index);
            let used_by_pip = self.inner.pip_track_index() == Some(att.track_index);
            let shutdown = self.inner.shutdown.load(Ordering::Acquire);
            if shutdown || (!used_by_main && !used_by_pip) {
                source.pause();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sender_same_channel_identifies_only_own_sink() {
        let (tx_a, _rx_a) = mpsc::unbounded_channel();
        let (tx_b, _rx_b) = mpsc::unbounded_channel();
        let sink_a = VideoFrameSink::Async(tx_a.clone());
        let sink_b = VideoFrameSink::Async(tx_b.clone());
        assert!(sink_matches(&sink_a, &tx_a));
        assert!(!sink_matches(&sink_b, &tx_a));
        let mut vec = vec![sink_a, sink_b];
        vec.retain(|s| !sink_matches(s, &tx_a));
        assert_eq!(vec.len(), 1);
        assert!(sink_matches(&vec[0], &tx_b));
    }
}
