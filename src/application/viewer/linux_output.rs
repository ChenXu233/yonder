//! Bind the shared viewing owner to the eframe viewport. The main picture uses
//! the owner’s forwarder; secondary panes subscribe to their own registered tracks.
use super::{Playback, ScreenStreams, VideoPicture, ViewerWindow, mutex_lock};
use crate::account::client::AuthenticatedClient;
use crate::connection_progress::ConnectionProgress;
use crate::features::stream_control::StreamControlHandle;
use crate::session::controller::{
    ConnectionProgressReporter, VideoInput,
    viewing::{Presentation, SwitchRequest, VideoPlayer},
};
use crate::transport::rtc::{NativePeer, VideoFrameSink};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

pub(crate) struct LinuxOutput {
    pub ctx: egui::Context,
    pub viewport: egui::ViewportId,
    pub state: Arc<Mutex<ViewerWindow>>,
}

pub(crate) struct Player {
    streams: ScreenStreams,
    screen: i32,
    picture: VideoPicture,
}

impl VideoPlayer for Player {
    fn video_sink(&self) -> VideoFrameSink {
        self.picture.sink()
    }

    fn ensure_running(&self) -> Result<()> {
        if let Some(error) = mutex_lock(&self.picture.error).as_ref() {
            anyhow::bail!("{error}");
        }
        ensure!(
            self.picture
                .decoder
                .as_ref()
                .is_some_and(|worker| !worker.is_finished()),
            "video decoder stopped"
        );
        Ok(())
    }

    async fn startup(&mut self) -> Result<()> {
        (&mut self.picture.startup)
            .await
            .context("decoder stopped during startup")?
            .map_err(anyhow::Error::msg)
    }
}

impl LinuxOutput {
    fn present(&self, playback: Playback) {
        let mut state = mutex_lock(&self.state);
        state.playback = Some(playback);
        state.progress = ConnectionProgress::ready("");
        self.ctx.request_repaint_of(self.viewport);
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

impl Presentation for LinuxOutput {
    type Display = ();
    type Video = Player;

    fn enable_switching(
        &mut self,
        _: Arc<AuthenticatedClient>,
        current: String,
        _: tokio::sync::mpsc::Sender<SwitchRequest>,
        _: CancellationToken,
    ) {
        // The center opens the destination viewport and waits for its first
        // picture before closing this one. Never replace the source in-place.
        mutex_lock(&self.state).current_device = Some(current);
    }

    fn switch_failed(&self, message: String) {
        mutex_lock(&self.state).progress = ConnectionProgress::failed(message);
        self.ctx.request_repaint_of(self.viewport);
    }

    async fn replace_room(
        &self,
        alias: &str,
        _: bool,
        progress: ConnectionProgress,
        _: Option<(&str, &str)>,
        reporter: &mut ConnectionProgressReporter,
        cancel: &CancellationToken,
    ) -> Result<()> {
        ensure!(!cancel.is_cancelled(), "viewer closed");
        {
            let mut state = mutex_lock(&self.state);
            state.playback = None;
            state.alias = alias.to_owned();
        }
        reporter(progress);
        Ok(())
    }

    fn listening(
        &mut self,
        control: StreamControlHandle,
        alias: &str,
        error: Option<String>,
    ) -> Result<()> {
        mutex_lock(&self.state).alias = alias.to_owned();
        self.present(Playback::audio(control, error));
        Ok(())
    }

    async fn launch_video(
        &self,
        peer: &Arc<NativePeer>,
        input: VideoInput,
        alias: &str,
        _: (),
    ) -> Result<Player> {
        mutex_lock(&self.state).alias = alias.to_owned();
        let streams = ScreenStreams::new(peer, input.profile);
        let screen = streams
            .control()
            .snapshot()
            .screens
            .into_iter()
            .find(|s| s.video_track_index == input.index)
            .context(crate::i18n::t().viewer.display_mapping_changed)?;
        let track = peer
            .video_tracks()
            .get(input.index)
            .context(crate::i18n::t().viewer.display_no_video)?;
        streams.set_visible(vec![screen.id]);
        let picture = VideoPicture::start(
            self.ctx.clone(),
            self.viewport,
            input.profile,
            &track,
            &screen,
        )?;
        Ok(Player {
            streams,
            screen: screen.id,
            picture,
        })
    }

    fn playing(&mut self, video: Player) -> Result<()> {
        self.present(Playback::video(
            video.streams,
            &self.ctx,
            self.viewport,
            video.screen,
            video.picture,
        ));
        Ok(())
    }

    fn close_video(&mut self) {
        mutex_lock(&self.state).playback = None;
        self.ctx.request_repaint_of(self.viewport);
    }
}

#[tokio::test]
async fn audio_view_releases_the_old_room_before_reporting_the_new_one() {
    use crate::diagnostics::performance::PerformanceMonitor;
    use crate::features::stream_control::ControlEndpoints;
    use crate::media::{ConnectionMediaOptions, LocalDisplayInfo};
    let profile = ConnectionMediaOptions::default()
        .resolve(LocalDisplayInfo::FALLBACK)
        .unwrap();
    let control = StreamControlHandle::new(
        profile,
        PerformanceMonitor::new(""),
        ControlEndpoints::native(),
        crate::protocol::peer::hello(&[]),
    )
    .0;
    let cancel = CancellationToken::new();
    let state = Arc::new(Mutex::new(ViewerWindow {
        alias: "first".into(),
        cancel: cancel.clone(),
        current_device: None,
        playback: None,
        progress: ConnectionProgress::working(1, "first", ""),
    }));
    let mut output = LinuxOutput {
        ctx: Default::default(),
        viewport: egui::ViewportId::ROOT,
        state: state.clone(),
    };
    output.listening(control, "first", None).unwrap();
    assert!(mutex_lock(&state).is_presenting());
    let observed = state.clone();
    let mut reporter: ConnectionProgressReporter = Arc::new(move |progress| {
        let mut view = mutex_lock(&observed);
        assert!(!view.is_presenting());
        view.progress = progress;
    });
    output
        .replace_room(
            "second",
            false,
            ConnectionProgress::working(1, "second", ""),
            None,
            &mut reporter,
            &cancel,
        )
        .await
        .unwrap();
    let view = mutex_lock(&state);
    assert_eq!(view.alias, "second");
    assert_eq!(view.progress.title, "second");
}
