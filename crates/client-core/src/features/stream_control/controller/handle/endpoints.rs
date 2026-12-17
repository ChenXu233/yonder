//! What the stream controls drive on this computer. The application owns the
//! devices and gives the controls these views of them; it keeps the devices
//! themselves for its own interface. Keyboard and mouse input is the shared
//! [`RemoteInput`], which the application feeds.
use crate::features::remote_input::RemoteInput;
use crate::media::audio::AudioSettings;
use crate::media::camera::Params;
use anyhow::Result;
use std::sync::Arc;

/// Playback of the remote desktop's sound.
pub trait Playback: Send + Sync {
    fn settings(&self) -> AudioSettings;
    fn set_settings(&self, settings: AudioSettings);
    fn set_cinema(&self, cinema: bool);
}

/// Clipboard exchange with the remote desktop.
pub trait Clipboard: Send + Sync {
    fn set_enabled(&self, enabled: bool) -> Result<()>;
    fn set_files(&self, enabled: bool);
    fn policy(&self, ready: bool, auto: bool, files: bool);
    fn suspend(&self);
    /// Show `error` as the clipboard's failure and drop what was pending.
    fn protocol_error(&self, error: String);
}

/// This computer's microphone, sent to the host on request.
pub trait Microphone: Send + Sync {
    /// The session negotiated a microphone track.
    fn configured(&self) -> bool;
    fn enabled(&self) -> bool;
    fn start(&self) -> Result<()>;
    fn disconnect(&self);
    /// Request `seq` asks the host to take, or stop taking, the microphone.
    fn request(&self, seq: i64, enabled: bool);
    fn answered(&self, seq: i64, result: Result<(), String>);
    /// The host's own report of the microphone's state.
    fn event(&self, state: i32);
    fn needs_cleanup(&self) -> bool;
}

/// Dragging files between this computer and the remote desktop.
pub trait DragDrop: Send + Sync {
    fn enable(&self, enabled: bool);
}

/// What only the application knows about this computer and its user.
pub trait Local: Send + Sync {
    /// A local display shows HDR now.
    fn any_hdr(&self) -> bool;
    /// The codec the user prefers for every device.
    fn codec_preference(&self) -> crate::media::CodecPreference;
    /// The name of a session capability in the interface.
    fn capability_label(&self, capability: &str) -> &'static str;
    /// The host announced that it installs an update and comes back.
    fn host_updating(&self);
    /// The colour of this user's pointer for the other participants
    /// (0xRRGGBB; 0 leaves the choice to the host). Asked about once a second:
    /// a change during a session is sent to the host.
    fn pointer_color(&self) -> u32;
}

/// Saves the camera parameters this viewer chose for a device.
pub type CameraSaver = Arc<dyn Fn(i32, Option<Params>) + Send + Sync>;

#[derive(Clone)]
pub struct ControlEndpoints {
    pub microphone: Arc<dyn Microphone>,
    pub clipboard: Arc<dyn Clipboard>,
    pub drag_drop: Arc<dyn DragDrop>,
    pub files: Arc<crate::features::file_transfer::controller::Transport>,
    /// Keyboard and mouse for the remote desktop: the application feeds it
    /// what it captures and sends what it hands out.
    pub mouse: RemoteInput,
    pub audio: Arc<dyn Playback>,
    pub local: Arc<dyn Local>,
}

/// Stands in for a device this frontend does not have: nothing is captured,
/// played or exchanged, and asking for it is refused where that can be said.
pub struct NoDevice;

impl Playback for NoDevice {
    fn settings(&self) -> AudioSettings {
        AudioSettings {
            volume: 100,
            muted: true,
        }
    }
    fn set_settings(&self, _settings: AudioSettings) {}
    fn set_cinema(&self, _cinema: bool) {}
}

impl Clipboard for NoDevice {
    fn set_enabled(&self, _enabled: bool) -> Result<()> {
        Ok(())
    }
    fn set_files(&self, _enabled: bool) {}
    fn policy(&self, _ready: bool, _auto: bool, _files: bool) {}
    fn suspend(&self) {}
    fn protocol_error(&self, _error: String) {}
}

impl Microphone for NoDevice {
    fn configured(&self) -> bool {
        false
    }
    fn enabled(&self) -> bool {
        false
    }
    fn start(&self) -> Result<()> {
        Ok(())
    }
    fn disconnect(&self) {}
    fn request(&self, _seq: i64, _enabled: bool) {}
    fn answered(&self, _seq: i64, _result: Result<(), String>) {}
    fn event(&self, _state: i32) {}
    fn needs_cleanup(&self) -> bool {
        false
    }
}

impl DragDrop for NoDevice {
    fn enable(&self, _enabled: bool) {}
}

impl Local for NoDevice {
    fn any_hdr(&self) -> bool {
        false
    }
    fn codec_preference(&self) -> crate::media::CodecPreference {
        Default::default()
    }
    fn capability_label(&self, _capability: &str) -> &'static str {
        ""
    }
    fn host_updating(&self) {}
    fn pointer_color(&self) -> u32 {
        0
    }
}

impl ControlEndpoints {
    /// The endpoints of a frontend with none of these devices: it watches.
    pub fn watching() -> Self {
        Self {
            microphone: Arc::new(NoDevice),
            clipboard: Arc::new(NoDevice),
            drag_drop: Arc::new(NoDevice),
            files: Default::default(),
            mouse: RemoteInput::default(),
            audio: Arc::new(NoDevice),
            local: Arc::new(NoDevice),
        }
    }
}
