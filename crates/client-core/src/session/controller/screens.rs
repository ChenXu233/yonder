//! Track selection, capture lifetime and decoder reuse across multiple views.
use super::{peer::SessionPeer, tracks::VideoTrackSource, viewing::VideoPlayer};
use crate::features::stream_control::controller::handle::{
    DisplayTopologyStatus, RemoteScreen, StreamControlHandle,
};
use anyhow::{Context, Result, anyhow};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub enum Issue {
    Disconnected,
    NoVideo,
    Closed,
    MappingChanged,
    DecoderTimeout,
}

pub trait Decoder: VideoPlayer + Sync + 'static {
    fn track_index(&self) -> i32;
    fn screen_id(&self) -> i32;
    fn bind_screen(&self, screen: &RemoteScreen) -> bool;
    fn is_software(&self) -> bool;
    fn decode_paused(&self) -> bool;
    fn pause_software(&self) -> impl Future<Output = Result<()>> + Send;
    fn resume_decode(&self) -> bool;
    fn close(&self);
}

pub struct Playback<P, D> {
    peer: Weak<P>,
    control: StreamControlHandle,
    message: fn(Issue) -> &'static str,
    visible: watch::Sender<Vec<i32>>,
    runtime: tokio::runtime::Handle,
    decoders: Mutex<HashMap<i32, Arc<D>>>,
    opening: tokio::sync::Mutex<()>,
    capture_lock: Arc<tokio::sync::Mutex<HashSet<i32>>>,
    visibility_update: AtomicBool,
}

impl<P: AsRef<SessionPeer> + Send + Sync + 'static, D: Decoder> Playback<P, D> {
    pub fn new(peer: &Arc<P>, initial: i32, message: fn(Issue) -> &'static str) -> Arc<Self> {
        let session = peer.as_ref().as_ref();
        let control = session.stream_control().clone();
        let (visible, mut receiver) = watch::channel(vec![initial]);
        let activity_control = control.clone();
        let capture_lock = Arc::new(tokio::sync::Mutex::new(HashSet::new()));
        let activity_lock = Arc::clone(&capture_lock);
        session.spawn_viewing_task(async move {
            let mut inactive = Inactive::default();
            let mut tick = tokio::time::interval(Duration::from_millis(250));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    changed = receiver.changed() => if changed.is_err() { break; },
                    _ = tick.tick() => {},
                }
                let visible = receiver.borrow_and_update().clone();
                let screens = activity_control.snapshot().screens;
                inactive.retain(&screens);
                activity_lock
                    .lock()
                    .await
                    .retain(|id| screens.iter().any(|screen| screen.id == *id));
                for screen in screens {
                    if !inactive.due(screen.id, screen.video_track_index, &visible, Instant::now()) {
                        continue;
                    }
                    let mut stopped = activity_lock.lock().await;
                    if receiver.borrow().contains(&screen.id) || !stopped.insert(screen.id) {
                        continue;
                    }
                    // Never use the all-screen stop: other windows keep playing.
                    if let Err(error) = activity_control.set_screen_capture(screen.id, false).await {
                        tracing::warn!(screen_id = screen.id, %error, "stop inactive screen capture failed");
                    }
                }
            }
        });
        Arc::new(Self {
            peer: Arc::downgrade(peer),
            control,
            message,
            visible,
            runtime: tokio::runtime::Handle::current(),
            decoders: Mutex::new(HashMap::new()),
            opening: tokio::sync::Mutex::new(()),
            capture_lock,
            visibility_update: AtomicBool::new(false),
        })
    }

    fn decoders(&self) -> MutexGuard<'_, HashMap<i32, Arc<D>>> {
        self.decoders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn topology(&self) -> DisplayTopologyStatus {
        self.control.snapshot().topology
    }

    pub fn screens(&self) -> Vec<RemoteScreen> {
        self.control
            .snapshot()
            .screens
            .into_iter()
            .filter(|screen| screen.id >= 0)
            .collect()
    }

    pub fn set_visible(self: &Arc<Self>, mut screens: Vec<i32>) {
        screens.sort_unstable();
        screens.dedup();
        let changed = self.visible.send_if_modified(|current| {
            if *current == screens {
                false
            } else {
                *current = screens;
                true
            }
        });
        let wanted = self.visible.borrow().clone();
        let needs_update = self.decoders().values().any(|session| {
            session.is_software()
                && session.decode_paused() == wanted.contains(&session.screen_id())
        });
        if !(changed || needs_update) || self.visibility_update.swap(true, Ordering::AcqRel) {
            return;
        }
        let factory = self.clone();
        self.runtime.spawn(async move {
            let _opening = factory.opening.lock().await;
            let visible = factory.visible.borrow().clone();
            let sessions = factory.decoders().values().cloned().collect::<Vec<_>>();
            // Release hidden CPU decoders before resuming the selected one.
            // Late RTP for a paused decoder is retired without decoding.
            for session in &sessions {
                if session.is_software()
                    && !visible.contains(&session.screen_id())
                    && let Err(error) = session.pause_software().await
                {
                    tracing::debug!(%error, "hidden software decoder already stopped");
                }
            }
            for session in sessions {
                if session.is_software()
                    && factory.visible.borrow().contains(&session.screen_id())
                    && session.resume_decode()
                {
                    if let Some(owner) = factory.peer.upgrade() {
                        let peer = owner.as_ref().as_ref();
                        match factory.capture_track(peer, session.screen_id()).await {
                            Ok(track) => {
                                let _ = peer.request_keyframe(track.metadata.ssrc).await;
                            }
                            Err(error) => {
                                tracing::warn!(%error, "resume software screen capture failed")
                            }
                        }
                    }
                }
            }
            factory.visibility_update.store(false, Ordering::Release);
        });
    }

    pub fn focus(&self, screen_id: i32) {
        if let Some(peer) = self.peer.upgrade()
            && let Some(screen) = self
                .screens()
                .into_iter()
                .find(|screen| screen.id == screen_id)
            && let Some(track) = peer
                .as_ref()
                .as_ref()
                .video_tracks()
                .get(screen.video_track_index)
        {
            peer.as_ref()
                .as_ref()
                .select_viewed_video_track(track.index);
        }
    }

    /// Supply a player only when there is no reusable decoder on this track.
    pub fn open<F: Future<Output = Result<D>> + Send + 'static>(
        self: &Arc<Self>,
        screen_id: i32,
        launch: impl FnOnce(Arc<VideoTrackSource>, (u32, u32)) -> F + Send + 'static,
        replace: Option<i32>,
        cancelled_pending: Option<i32>,
        ready: impl FnOnce() + Send + 'static,
    ) -> (
        tokio::task::JoinHandle<()>,
        tokio::sync::oneshot::Receiver<Result<Arc<D>>>,
    ) {
        let replace_software = replace.is_some_and(|id| {
            self.decoders()
                .values()
                .any(|session| session.screen_id() == id && session.is_software())
        });
        self.visible.send_modify(|visible| {
            show(
                visible,
                screen_id,
                replace.filter(|_| replace_software),
                cancelled_pending,
            )
        });
        let (send, receive) = tokio::sync::oneshot::channel();
        let factory = self.clone();
        let task = self.runtime.spawn(async move {
            let result = factory.open_screen(screen_id, launch, replace).await;
            let _ = send.send(result);
            ready();
        });
        (task, receive)
    }

    pub fn register(&self, session: Arc<D>) {
        self.decoders().insert(session.track_index(), session);
    }

    pub fn close_decoders(&self) {
        for session in self.decoders().values() {
            session.close();
        }
        self.decoders().clear();
    }

    async fn capture_track(
        &self,
        peer: &SessionPeer,
        screen_id: i32,
    ) -> Result<Arc<VideoTrackSource>> {
        let generation = {
            let mut stopped = self.capture_lock.lock().await;
            let snapshot = self.control.snapshot();
            let screen = snapshot
                .screens
                .iter()
                .find(|screen| screen.id == screen_id)
                .context((self.message)(Issue::Disconnected))?;
            if screen.video_track_index < 0 || stopped.contains(&screen_id) {
                // Keep restart required until the new mapping arrives, including cancellation.
                // A local stop may already be sent while its ScreenSources is still in flight.
                stopped.insert(screen_id);
                if screen.display.is_camera() {
                    self.control.open_camera(screen_id).await?;
                } else {
                    self.control.set_screen_capture(screen_id, true).await?;
                }
                Some(snapshot.screens_generation)
            } else {
                None
            }
        };
        let track = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let snapshot = self.control.snapshot();
                let screen = snapshot
                    .screens
                    .iter()
                    .find(|screen| screen.id == screen_id)
                    .context((self.message)(Issue::Disconnected))?;
                if mapping_ready(
                    generation,
                    snapshot.screens_generation,
                    screen.video_track_index,
                ) && let Some(track) = peer.video_tracks().get(screen.video_track_index)
                {
                    return Ok::<_, anyhow::Error>(track);
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .map_err(|_| anyhow!((self.message)(Issue::NoVideo)))??;
        if generation.is_some() {
            self.capture_lock.lock().await.remove(&screen_id);
        }
        Ok(track)
    }

    async fn open_screen<F: Future<Output = Result<D>> + Send>(
        &self,
        screen_id: i32,
        launch: impl FnOnce(Arc<VideoTrackSource>, (u32, u32)) -> F + Send,
        replace: Option<i32>,
    ) -> Result<Arc<D>> {
        let switch_started = Instant::now();
        let _opening = self.opening.lock().await;
        let owner = self.peer.upgrade().context((self.message)(Issue::Closed))?;
        let peer = owner.as_ref().as_ref();
        let existing_sessions = self.decoders().values().cloned().collect::<Vec<_>>();
        for session in existing_sessions {
            if session.is_software()
                && session.screen_id() != screen_id
                && (Some(session.screen_id()) == replace
                    || !self.visible.borrow().contains(&session.screen_id()))
            {
                self.visible
                    .send_modify(|visible| visible.retain(|id| *id != session.screen_id()));
                session.pause_software().await?;
            }
        }
        let track = self.capture_track(peer, screen_id).await?;
        let screen = self
            .screens()
            .into_iter()
            .find(|screen| screen.id == screen_id && screen.video_track_index == track.index)
            .context((self.message)(Issue::MappingChanged))?;
        tracing::debug!(
            screen_id,
            elapsed_ms = switch_started.elapsed().as_secs_f64() * 1000.0,
            "screen switch mapping ready"
        );
        let existing = { self.decoders().get(&track.index).cloned() };
        if let Some(session) = existing {
            let rebound = session.bind_screen(&screen);
            if session.resume_decode() || rebound {
                peer.request_keyframe(track.metadata.ssrc).await?;
            }
            tracing::debug!(
                screen_id,
                elapsed_ms = switch_started.elapsed().as_secs_f64() * 1000.0,
                "screen switch decoder reused"
            );
            return Ok(session);
        }
        let mut session = launch(Arc::clone(&track), (screen.width, screen.height)).await?;
        session.bind_screen(&screen);
        track.add_sink(session.video_sink()).await;
        track.start();
        peer.request_keyframe(track.metadata.ssrc).await?;
        tokio::time::timeout(Duration::from_secs(12), session.startup())
            .await
            .context((self.message)(Issue::DecoderTimeout))??;
        let session = Arc::new(session);
        self.register(Arc::clone(&session));
        Ok(session)
    }
}

fn show(
    visible: &mut Vec<i32>,
    screen_id: i32,
    replace_software: Option<i32>,
    cancelled_pending: Option<i32>,
) {
    visible.retain(|id| Some(*id) != cancelled_pending && Some(*id) != replace_software);
    if !visible.contains(&screen_id) {
        visible.push(screen_id);
    }
}

fn mapping_ready(previous: Option<u64>, current: u64, track: i32) -> bool {
    previous.is_none_or(|generation| current > generation) && track >= 0
}

#[derive(Default)]
struct Inactive(HashMap<i32, Instant>);

impl Inactive {
    fn retain(&mut self, screens: &[RemoteScreen]) {
        self.0
            .retain(|id, _| screens.iter().any(|screen| screen.id == *id));
    }

    fn due(&mut self, id: i32, track: i32, visible: &[i32], now: Instant) -> bool {
        if id < 0 {
            return false;
        }
        if visible.contains(&id) {
            self.0.remove(&id);
            return false;
        }
        track >= 0 && now.duration_since(*self.0.entry(id).or_insert(now)) >= Duration::from_secs(5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visible_or_removed_screen_restarts_the_idle_period() {
        let mut inactive = Inactive::default();
        let start = Instant::now();
        let at = |n| start + Duration::from_secs(n);
        assert!(!inactive.due(1, 3, &[0], at(0)));
        assert!(!inactive.due(1, 3, &[0], at(4)));
        assert!(inactive.due(1, 3, &[0], at(5)));
        assert!(!inactive.due(1, 3, &[1], at(6)));
        assert!(!inactive.due(1, 3, &[0], at(7)));
        inactive.retain(&[]);
        assert!(!inactive.due(1, 3, &[0], at(12)));
        assert!(!inactive.due(-1, 1, &[], at(12)));
        assert!(!inactive.due(-1, 1, &[], at(20)));
    }

    #[test]
    fn replacing_a_software_view_keeps_other_windows_and_waits_for_a_fresh_binding() {
        let mut visible = vec![1, 2, 3];
        show(&mut visible, 4, Some(1), Some(2));
        assert_eq!(visible, [3, 4]);
        show(&mut visible, 4, None, None);
        assert_eq!(visible, [3, 4]);
        assert!(!mapping_ready(Some(3), 3, 4));
        assert!(!mapping_ready(Some(3), 4, -1));
        assert!(mapping_ready(Some(3), 4, 1));
        assert!(mapping_ready(None, 3, 4));
    }
}
