//! Voice-channel camera and screen-share encoding, pacing and local previews.
use super::parameters::Bounds;
use super::sending::Timeline;
use crate::features::voice::session::Backend;
use crate::media::encoding::Encoded;
use crate::media::encoding::{QualityTarget, Rate};
use crate::media::geometry::Tier;
use anyhow::Result;
use farwing_net::send::Transport;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// The camera: 720p30 at most 1.2 Mbps and 320×180 at 15 fps, 80 kbps.
pub const CAM_HI: (u32, u32, u32) = (1280, 720, 1_200_000);
pub const CAM_LO: (u32, u32, u32) = (320, 180, 80_000);
pub const CAM_HI_FPS: u32 = 30;
pub const CAM_LO_FPS: u32 = 15;
/// A share's 720p30 copy, encoded while someone watches it.
pub const SCREEN_720: (u32, u32, u32) = (1280, 720, 3_000_000);

/// A screen share's picture: 720p or 1080p at 30 or 60 frames per second
/// (`chat-design.md` §8.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    P720F30,
    P720F60,
    P1080F30,
    P1080F60,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Self::P720F30, Self::P720F60, Self::P1080F30, Self::P1080F60];

    /// Size limit, frames per second and rate limit.
    pub fn shape(self) -> ((u32, u32), u32, u32) {
        match self {
            Self::P720F30 => ((1280, 720), 30, 3_000_000),
            Self::P720F60 => ((1280, 720), 60, 4_000_000),
            Self::P1080F30 => ((1920, 1080), 30, 4_000_000),
            Self::P1080F60 => ((1920, 1080), 60, 6_000_000),
        }
    }

    /// As the voice state names it (`720p30`…).
    pub fn name(self) -> &'static str {
        match self {
            Self::P720F30 => "720p30",
            Self::P720F60 => "720p60",
            Self::P1080F30 => "1080p30",
            Self::P1080F60 => "1080p60",
        }
    }
}

pub fn bounds(maximum: u32) -> Bounds {
    Bounds {
        reservation: (maximum / 4).min(1_000_000),
        maximum,
        initial: maximum / 2,
        probe: 0,
    }
}

pub fn rate(bps: u32, fps: u32, tier: Tier) -> Rate {
    Rate {
        target: bps,
        peak: bps + bps / 2,
        fps,
        tier,
        quality_target: QualityTarget { bitrate: bps, fps },
        smooth: false,
    }
}

/// Created and used on the capture thread, including any GPU resources.
pub trait Capture: Sized {
    type Frame: Frame;
    type Encoder: Encoder<Self> + Default;
    fn backend(&self) -> &'static str;
    /// None when the shared window has closed.
    fn minimized(&self) -> Option<bool>;
    fn next(
        &mut self,
        timeout: u32,
        tier: Tier,
        maximum: (u32, u32),
    ) -> Result<Option<Self::Frame>>;
    fn scaled(
        &mut self,
        frame: &Self::Frame,
        tier: Tier,
        maximum: (u32, u32),
    ) -> Result<Self::Frame>;
}

pub trait Frame {
    fn size(&self) -> (u32, u32);
    fn captured(&self) -> Instant;
}

/// Encode using the same capture device as the source frame.
pub trait Encoder<C: Capture> {
    fn encode(
        &mut self,
        source: &C,
        frame: &C::Frame,
        room: (u32, u32),
        rate: Rate,
        timestamp: i64,
        keyframe: bool,
    ) -> Result<Vec<Encoded>>;
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The share's state the capture thread reads and sets.
pub(crate) struct ShareControl {
    pub quality: Mutex<Quality>,
    /// Someone watches the 720p30 copy.
    pub copy: AtomicBool,
    /// The shared window is minimized (its last picture stays).
    pub minimized: AtomicBool,
    /// The capture stopped (the window closed, the screen went away).
    pub ended: AtomicBool,
}

/// One picture track: where its frames go, and its share of the link.
pub(crate) struct VideoSlot<B: Backend> {
    backend: B,
    pub kind: &'static str,
    frames: mpsc::Sender<Encoded>,
    pub keyframe: Arc<AtomicBool>,
    transport: Transport,
    timeline: Arc<Timeline>,
    /// This device's own view of what the track sends.
    preview: Mutex<Option<Preview<B::Picture>>>,
}

impl<B: Backend> VideoSlot<B> {
    pub(crate) fn new(
        backend: B,
        kind: &'static str,
        frames: mpsc::Sender<Encoded>,
        keyframe: Arc<AtomicBool>,
        transport: Transport,
        timeline: Arc<Timeline>,
    ) -> Self {
        Self {
            backend,
            kind,
            frames,
            keyframe,
            transport,
            timeline,
            preview: Mutex::new(None),
        }
    }

    pub(crate) fn own_picture(&self) -> Option<B::Picture> {
        lock(&self.preview).as_ref()?.picture()
    }

    /// What it may send now (bit/s), within `cap`.
    fn rate(&self, cap: u32) -> u32 {
        self.transport.media_rate().clamp(cap.min(150_000), cap)
    }

    /// A receiver or the packetizer asked for a keyframe.
    fn take_keyframe(&self) -> bool {
        self.keyframe.swap(false, Ordering::AcqRel)
    }

    /// The track sends now, within `maximum` bit/s (`None`: it does not).
    pub(crate) fn activate(&self, maximum: Option<u32>) {
        match maximum {
            Some(maximum) => self.transport.configure(bounds(maximum)),
            None => self.transport.pause(),
        }
    }

    fn timestamp(&self, captured: Instant) -> i64 {
        (captured
            .saturating_duration_since(self.timeline.started)
            .as_nanos()
            / 100) as i64
    }

    /// `false` once the uplink is gone.
    fn send(&self, frame: Encoded) -> bool {
        if lock(&self.preview)
            .as_ref()
            .is_some_and(|p| p.push(&frame.data, frame.keyframe))
        {
            self.keyframe.store(true, Ordering::Release);
        }
        self.frames.blocking_send(frame).is_ok()
    }

    /// Shows what the track sends on this device too, or stops.
    pub(crate) fn show_here(&self, on: bool) {
        *lock(&self.preview) = on.then(|| Preview::start(self.backend.clone())).flatten();
    }
}

/// This device's own camera or share as it sends it: the encoded frames
/// (before end-to-end encryption) decoded like a watched track's, so the
/// stage shows what the others see.
struct Preview<P> {
    frames: SyncSender<(Vec<u8>, bool)>,
    picture: Arc<Mutex<Option<P>>>,
    wants_keyframe: Arc<AtomicBool>,
    /// A frame did not fit: the next ones wait for a keyframe.
    broken: AtomicBool,
}

impl<P: Clone + Send + 'static> Preview<P> {
    fn start(backend: impl Backend<Picture = P>) -> Option<Self> {
        let picture: Arc<Mutex<Option<P>>> = Arc::default();
        let wants_keyframe = Arc::new(AtomicBool::new(false));
        let (frames, rx) = std::sync::mpsc::sync_channel::<(Vec<u8>, bool)>(4);
        let (shown, wants) = (Arc::clone(&picture), Arc::clone(&wants_keyframe));
        std::thread::Builder::new()
            .name("voice-preview".into())
            .spawn(move || {
                if let Err(e) = backend.decode(&rx, &shown, &AtomicU64::new(0), &wants, true) {
                    tracing::warn!(error = %format!("{e:#}"), "voice preview stopped");
                }
            })
            .ok()?;
        Some(Self {
            frames,
            picture,
            wants_keyframe,
            broken: AtomicBool::new(false),
        })
    }

    /// Takes a frame as sent (Annex B); true when it needs a keyframe.
    fn push(&self, frame: &[u8], keyframe: bool) -> bool {
        if keyframe || !self.broken.load(Ordering::Acquire) {
            let full = matches!(
                self.frames.try_send((frame.to_vec(), keyframe)),
                Err(TrySendError::Full(_))
            );
            self.broken.store(full, Ordering::Release);
        }
        self.wants_keyframe.swap(false, Ordering::AcqRel) || self.broken.load(Ordering::Acquire)
    }

    fn picture(&self) -> Option<P> {
        lock(&self.picture).clone()
    }
}

/// One encoding of a capture: its encoder (made for the first picture's
/// size, set to another size on the same session where the driver allows)
/// and slot.
struct Encoding<'a, B: Backend> {
    slot: &'a VideoSlot<B>,
    cap: u32,
    fps: u32,
    tier: Tier,
    /// The largest picture this encoding takes.
    room: (u32, u32),
    encoder: <B::Capture as Capture>::Encoder,
    last: Option<Instant>,
}

impl<'a, B: Backend> Encoding<'a, B> {
    fn new(slot: &'a VideoSlot<B>, cap: u32, fps: u32, tier: Tier, room: (u32, u32)) -> Self {
        Self {
            slot,
            cap,
            fps,
            tier,
            room,
            encoder: Default::default(),
            last: None,
        }
    }

    /// Time for another picture at this encoding's rate.
    fn due(&self, now: Instant) -> bool {
        self.last.is_none_or(|t| {
            now.duration_since(t) + Duration::from_millis(3) >= Duration::from_secs(1) / self.fps
        })
    }

    fn encode(
        &mut self,
        source: &B::Capture,
        frame: &<B::Capture as Capture>::Frame,
        captured: Instant,
    ) -> Result<bool> {
        let bps = self.slot.rate(self.cap);
        let keyframe = self.slot.take_keyframe();
        if self.last.is_none() {
            let size = frame.size();
            tracing::info!(
                kind = self.slot.kind,
                width = size.0,
                height = size.1,
                bps,
                "voice picture: first frame"
            );
        }
        self.last = Some(captured);
        let frames = self.encoder.encode(
            source,
            frame,
            self.room,
            rate(bps, self.fps, self.tier),
            self.slot.timestamp(captured),
            keyframe,
        )?;
        for frame in frames {
            if !self.slot.send(frame) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub(crate) fn camera_loop<B: Backend>(
    spec: &crate::media::camera::Spec,
    hi: &VideoSlot<B>,
    lo: Option<&VideoSlot<B>>,
    stop: &AtomicBool,
) -> Result<()> {
    let mut source = hi.backend.camera(spec)?;
    tracing::info!(camera = %spec.name, width = spec.mode.width, height = spec.mode.height, "voice camera started");
    let mut big = Encoding::new(hi, CAM_HI.2, CAM_HI_FPS, Tier::P720, (CAM_HI.0, CAM_HI.1));
    let mut low =
        lo.map(|lo| Encoding::new(lo, CAM_LO.2, CAM_LO_FPS, Tier::P720, (CAM_LO.0, CAM_LO.1)));
    while !stop.load(Ordering::Acquire) {
        let Some(frame) = source.next(100, Tier::P720, (CAM_HI.0, CAM_HI.1))? else {
            continue;
        };
        let now = frame.captured();
        if big.due(now) && !big.encode(&source, &frame, now)? {
            break;
        }
        if let Some(low) = low.as_mut()
            && low.due(now)
        {
            let small = source.scaled(&frame, Tier::P720, (CAM_LO.0, CAM_LO.1))?;
            if !low.encode(&source, &small, now)? {
                break;
            }
        }
    }
    Ok(())
}

pub(crate) fn screen_loop<B: Backend>(
    shown: &B::Shown,
    main: &VideoSlot<B>,
    copy: Option<&VideoSlot<B>>,
    control: &ShareControl,
    stop: &AtomicBool,
) -> Result<()> {
    let mut source = main.backend.share(shown)?;
    let mut quality = *lock(&control.quality);
    tracing::info!(
        backend = source.backend(),
        quality = quality.name(),
        "voice screen share started"
    );
    let (_, fps, cap) = quality.shape();
    // Room for either quality: a change is the same encoder at a new size.
    let room = Quality::P1080F60.shape().0;
    let mut picture = Encoding::new(main, cap, fps, Tier::P1080, room);
    let mut p720 = copy.map(|copy| {
        Encoding::new(
            copy,
            SCREEN_720.2,
            30,
            Tier::P720,
            (SCREEN_720.0, SCREEN_720.1),
        )
    });
    let mut last = None;
    while !stop.load(Ordering::Acquire) {
        let Some(minimized) = source.minimized() else {
            tracing::info!("voice screen share: the window closed");
            break;
        };
        control.minimized.store(minimized, Ordering::Release);
        let now_quality = *lock(&control.quality);
        if now_quality != quality {
            quality = now_quality;
            let (_, fps, cap) = quality.shape();
            picture.fps = fps;
            picture.cap = cap;
            main.keyframe.store(true, Ordering::Release);
        }
        let (maximum, _, _) = quality.shape();
        let tier = if maximum.1 > 720 {
            Tier::P1080
        } else {
            Tier::P720
        };
        let frame = source.next(1000 / picture.fps.max(1), tier, maximum)?;
        let now = Instant::now();
        if let Some(frame) = frame {
            if last.is_none() {
                let (width, height) = frame.size();
                tracing::info!(width, height, "voice screen share: first picture");
            }
            last = Some(frame);
        } else if picture
            .last
            .is_some_and(|l| now.duration_since(l) < Duration::from_secs(1))
        {
            continue;
        }
        // Repeat a still screen at least once per second.
        let Some(frame) = last.as_ref() else { continue };
        if picture.due(now) && !picture.encode(&source, frame, now)? {
            break;
        }
        if let Some(p720) = p720.as_mut()
            && control.copy.load(Ordering::Acquire)
            && p720.due(now)
        {
            let small = source.scaled(frame, Tier::P720, (SCREEN_720.0, SCREEN_720.1))?;
            if !p720.encode(&source, &small, now)? {
                break;
            }
        }
    }
    Ok(())
}
