//! Bind the shared voice sessions to this profile's media devices.
use super::engine::Engine;
use super::settings::VoiceSettings;
use crate::account::client::AuthenticatedClient;
use crate::platform::voice_video::{
    self, Picture,
    capture::{Capture, Shown, SoundCapture},
};
use anyhow::Result;
use farwing_client_core::features::voice::session::Backend;
use farwing_client_core::media::publish::sending::Cipher;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64},
};
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;

#[derive(Clone, Copy)]
pub(crate) struct Windows;

impl Backend for Windows {
    type Client = AuthenticatedClient;
    type Engine = Engine;
    type Picture = Picture;
    type Shown = Shown;
    type Sound = SoundCapture;
    type Capture = Capture;

    fn audio(&self, settings: VoiceSettings) -> Engine {
        Engine::start(settings, &tokio::runtime::Handle::current())
    }

    fn send_config(&self) -> farwing_net::send::Config {
        crate::media::publish::sending::config()
    }

    fn camera(&self, spec: &crate::media::camera::Spec) -> Result<Capture> {
        Capture::camera(spec)
    }

    fn share(&self, shown: &Shown) -> Result<Capture> {
        Capture::share(shown)
    }

    fn whole_screen(&self, shown: &Shown) -> bool {
        matches!(shown, Shown::Screen(_))
    }

    fn start_sound(
        &self,
        track: Arc<TrackLocalStaticRTP>,
        cipher: Option<Cipher>,
        shown: &Shown,
    ) -> Result<SoundCapture> {
        shown.start_sound(farwing_audio::voice::share::sender(track, cipher)?)
    }

    fn decode(
        &self,
        frames: &std::sync::mpsc::Receiver<(Vec<u8>, bool)>,
        picture: &Mutex<Option<Picture>>,
        count: &AtomicU64,
        wants_keyframe: &AtomicBool,
        large: bool,
    ) -> Result<()> {
        voice_video::decode_loop(frames, picture, count, wants_keyframe, large)
    }
    fn dimensions(&self, picture: &Picture) -> (u32, u32) {
        (picture.width, picture.height)
    }
}
