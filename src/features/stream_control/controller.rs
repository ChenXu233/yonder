//! This application's end of the stream controls: the shared state machine
//! (`farwing_client_core`) drives the Windows devices through its endpoint
//! interfaces; the interface code reaches the devices themselves here.
use crate::diagnostics::performance::PerformanceMonitor;
use crate::features::remote_input::RemoteInput;
use crate::features::remote_upgrade::RemoteUpgrade;
use crate::features::viewing_settings::ViewingSettingsStore;
use crate::media::ConnectionMediaProfile;
use crate::media::audio::{AudioPlayback, AudioSettings};
use crate::media::camera::Params;
use crate::media::microphone::Microphone;
use anyhow::Result;
use farwing_client_core::features::stream_control::controller::handle as shared;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub use shared::*;

/// This application's devices of a session.
#[derive(Clone)]
pub(crate) struct NativeEndpoints {
    pub microphone: Microphone,
    pub clipboard: crate::features::clipboard::Clipboard,
    pub drag_drop: crate::features::drag_drop::controller::Controller,
    pub files: Arc<crate::features::file_transfer::Transport>,
    pub diagnostics: crate::diagnostics::remote::Controller,
    pub mouse: RemoteInput,
    pub audio: AudioPlayback,
}

/// The shared stream controls together with this application's devices.
#[derive(Clone)]
pub struct StreamControlHandle {
    shared: shared::StreamControlHandle,
    endpoints: NativeEndpoints,
    upgrade: Arc<Mutex<Option<RemoteUpgrade>>>,
}

impl std::ops::Deref for StreamControlHandle {
    type Target = shared::StreamControlHandle;
    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl StreamControlHandle {
    pub(crate) fn new(
        profile: ConnectionMediaProfile,
        performance: PerformanceMonitor,
        endpoints: NativeEndpoints,
        local_hello: crate::protocol::peer::Hello,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<OutgoingControlMessage>,
        mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        let upgrade = Arc::new(Mutex::new(None));
        let (shared, outgoing, echo) = shared::StreamControlHandle::new(
            profile,
            performance,
            shared::ControlEndpoints {
                microphone: Arc::new(endpoints.microphone.clone()),
                clipboard: Arc::new(endpoints.clipboard.clone()),
                drag_drop: Arc::new(endpoints.drag_drop.clone()),
                files: endpoints.files.clone(),
                mouse: endpoints.mouse.clone(),
                audio: Arc::new(endpoints.audio.clone()),
                local: Arc::new(Local {
                    upgrade: upgrade.clone(),
                    profile: Mutex::new(ProfileWatch::new()),
                }),
            },
            local_hello,
        );
        (
            Self {
                shared,
                endpoints,
                upgrade,
            },
            outgoing,
            echo,
        )
    }

    pub(crate) fn clipboard(&self) -> &crate::features::clipboard::Clipboard {
        &self.endpoints.clipboard
    }

    pub(crate) fn drag_drop(&self) -> &crate::features::drag_drop::controller::Controller {
        &self.endpoints.drag_drop
    }

    pub(crate) fn diagnostics(&self) -> &crate::diagnostics::remote::Controller {
        &self.endpoints.diagnostics
    }

    pub(crate) fn audio(&self) -> AudioPlayback {
        self.endpoints.audio.clone()
    }

    pub(crate) fn microphone(&self) -> &Microphone {
        &self.endpoints.microphone
    }

    pub(crate) fn set_remote_upgrade(&self, upgrade: RemoteUpgrade) {
        *lock(&self.upgrade) = Some(upgrade);
    }

    pub(crate) fn remote_upgrade(&self) -> Option<RemoteUpgrade> {
        lock(&self.upgrade).clone()
    }

    /// Remember the saved choices of this device's cameras and save later
    /// ones there.
    pub(crate) fn attach_camera_store(
        &self,
        store: ViewingSettingsStore,
        chosen: BTreeMap<i32, Params>,
    ) {
        self.shared.attach_camera_store(
            Arc::new(move |id, params| {
                let store = store.clone();
                tokio::spawn(async move {
                    if let Err(error) = store.save_camera(id, params).await {
                        tracing::warn!(error = %format!("{error:#}"), "camera parameters not saved");
                    }
                });
            }),
            chosen,
        );
    }
}

fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the shared controls ask of this computer.
struct Local {
    upgrade: Arc<Mutex<Option<RemoteUpgrade>>>,
    profile: Mutex<ProfileWatch>,
}

impl shared::endpoints::Local for Local {
    fn any_hdr(&self) -> bool {
        crate::platform::display_hdr::any_hdr()
    }
    fn codec_preference(&self) -> crate::media::CodecPreference {
        crate::media::preferences::load()
            .map(|options| options.codec)
            .unwrap_or_default()
    }
    fn capability_label(&self, capability: &str) -> &'static str {
        crate::i18n::cap_label(capability)
    }
    fn host_updating(&self) {
        if let Some(upgrade) = &*lock(&self.upgrade) {
            upgrade.host_updating();
        }
    }
    fn pointer_color(&self) -> u32 {
        lock(&self.profile).color()
    }
}

// Each method names the device's own one, so that a missing one fails to
// compile here instead of calling itself.
impl shared::endpoints::Playback for AudioPlayback {
    fn settings(&self) -> AudioSettings {
        AudioPlayback::settings(self)
    }
    fn set_settings(&self, settings: AudioSettings) {
        AudioPlayback::set_settings(self, settings)
    }
    fn set_cinema(&self, cinema: bool) {
        AudioPlayback::set_cinema(self, cinema)
    }
}

impl shared::endpoints::Clipboard for crate::features::clipboard::Clipboard {
    fn set_enabled(&self, enabled: bool) -> Result<()> {
        crate::features::clipboard::Clipboard::set_enabled(self, enabled)
    }
    fn set_files(&self, enabled: bool) {
        crate::features::clipboard::Clipboard::set_files(self, enabled)
    }
    fn policy(&self, ready: bool, auto: bool, files: bool) {
        crate::features::clipboard::Clipboard::policy(self, ready, auto, files)
    }
    fn suspend(&self) {
        crate::features::clipboard::Clipboard::suspend(self)
    }
    fn protocol_error(&self, error: String) {
        crate::features::clipboard::Clipboard::protocol_error(self, error)
    }
}

impl shared::endpoints::Microphone for Microphone {
    fn configured(&self) -> bool {
        Microphone::configured(self)
    }
    fn enabled(&self) -> bool {
        self.snapshot().enabled
    }
    fn start(&self) -> Result<()> {
        Microphone::start(self)
    }
    fn disconnect(&self) {
        Microphone::disconnect(self)
    }
    fn request(&self, seq: i64, enabled: bool) {
        Microphone::request(self, seq, enabled)
    }
    fn answered(&self, seq: i64, result: Result<(), String>) {
        Microphone::answered(self, seq, result)
    }
    fn event(&self, state: i32) {
        Microphone::event(self, state)
    }
    fn needs_cleanup(&self) -> bool {
        Microphone::needs_cleanup(self)
    }
}

impl shared::endpoints::DragDrop for crate::features::drag_drop::controller::Controller {
    fn enable(&self, enabled: bool) {
        crate::features::drag_drop::controller::Controller::enable(self, enabled)
    }
}

/// The cursor colour setting during a session: a changed colour is sent as
/// another `HELLO` request with the profile (the host applies the profile
/// of any `HELLO`; 0 returns to the colour the host gave). The settings file
/// is read again only when it changed.
struct ProfileWatch {
    modified: Option<std::time::SystemTime>,
    color: u32,
}

impl ProfileWatch {
    fn new() -> Self {
        Self {
            modified: crate::media::preferences::modified(),
            color: crate::media::preferences::load()
                .map(|options| options.pointer_color & 0x00FF_FFFF)
                .unwrap_or(0),
        }
    }

    /// The colour set now; a file that cannot be read keeps the last one.
    fn color(&mut self) -> u32 {
        let modified = crate::media::preferences::modified();
        if modified != self.modified {
            self.modified = modified;
            if let Ok(options) = crate::media::preferences::load() {
                self.color = options.pointer_color & 0x00FF_FFFF;
            }
        }
        self.color
    }
}
