//! What the stream controls drive on this computer. The application owns the
//! devices and gives the controls these views of them; it keeps the devices
//! themselves for its own interface. Keyboard and mouse input is the shared
//! [`RemoteInput`], which the application feeds.
use crate::features::clipboard::Clipboard as ClipboardExchange;
use crate::features::remote_input::RemoteInput;
use crate::media::audio::AudioSettings;
use crate::media::audio::encoder::{Config as Encoding, Quality};
use crate::media::camera::Params;
use anyhow::Result;
use bytes::Bytes;
use farwing_net::rtc::SessionWorkers;
use farwing_net::rtc::receive::Playout;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Weak};
use tokio::sync::watch;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtp_transceiver::rtp_sender::RTCRtpSender;
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;

/// A device closing; the session waits for it.
pub type Closing<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Playback of the remote desktop's sound.
pub trait Playback: Send + Sync {
    fn start(&self) -> Result<()>;
    fn suspend(&self);
    fn receiving(&self) -> bool;
    fn settings(&self) -> AudioSettings;
    fn set_settings(&self, settings: AudioSettings);
    fn set_cinema(&self, cinema: bool);
    /// Volume and mute as the user changes them, for saving.
    fn preference_updates(&self) -> watch::Receiver<Option<AudioSettings>>;
    /// How long the session's video waits so that picture and sound stay
    /// together; `forwarded`: the video comes through the server.
    fn video_playout(&self, forwarded: bool) -> Playout;
    /// A new source of the desktop's sound replaces the one before. The
    /// number goes with its packets; `None`: this output cannot play the
    /// format.
    fn select_source(&self, codec: &str, rate: u32, channels: u16) -> Option<u64>;
    /// The forwarder's sound replaces the current source until
    /// [`Self::end_forwarded`].
    fn select_forwarded(&self, codec: &str, rate: u32, channels: u16) -> Option<u64>;
    /// The source before forwarded `generation` plays again, unless another
    /// was selected since.
    fn end_forwarded(&self, generation: u64);
    /// A packet of source `generation`; one of an earlier source is dropped.
    fn receive(&self, generation: u64, data: Bytes, timestamp: u32, sequence: u16);
    /// Another stream to play with the source (the host's microphone).
    fn add_voice(&self) -> Result<Arc<dyn Voice>>;
    /// Stop playing and wait for the output to close.
    fn close(&self) -> Closing<'_>;
}

/// A stream played together with the desktop's sound.
pub trait Voice: Send + Sync {
    fn receive(&self, data: Bytes, timestamp: u32, sequence: u16);
    /// The stream ended: it leaves the mix.
    fn end(&self);
}

/// Clipboard exchange with the remote desktop.
pub trait Clipboard: Send + Sync {
    /// The exchange that owns the session and bulk frames for this connection.
    fn exchange(&self) -> Option<ClipboardExchange> {
        None
    }
    fn set_enabled(&self, enabled: bool) -> Result<()>;
    fn set_files(&self, enabled: bool);
    fn policy(&self, ready: bool, auto: bool, files: bool);
    fn suspend(&self);
    /// Show `error` as the clipboard's failure and drop what was pending.
    fn protocol_error(&self, error: String);
}

impl Clipboard for ClipboardExchange {
    fn exchange(&self) -> Option<ClipboardExchange> {
        Some(self.clone())
    }
    fn set_enabled(&self, enabled: bool) -> Result<()> {
        ClipboardExchange::set_enabled(self, enabled)
    }
    fn set_files(&self, enabled: bool) {
        ClipboardExchange::set_files(self, enabled)
    }
    fn policy(&self, ready: bool, auto: bool, files: bool) {
        ClipboardExchange::policy(self, ready, auto, files)
    }
    fn suspend(&self) {
        ClipboardExchange::suspend(self)
    }
    fn protocol_error(&self, error: String) {
        ClipboardExchange::protocol_error(self, error)
    }
}

/// This computer's microphone, sent to the host on request.
pub trait Microphone: Send + Sync {
    fn set_quality(&self, quality: Quality) -> Result<()>;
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
    /// The encoding negotiated for this session's microphone track; `None`:
    /// the session has none.
    fn configure(&self, encoding: Option<Encoding>);
    /// The quality the user chose as it changes, for saving.
    fn quality_updates(&self) -> watch::Receiver<Option<Quality>>;
    /// Send on the session's microphone track. What this starts runs on
    /// `workers` and ends with them.
    fn attach(
        &self,
        workers: &SessionWorkers,
        connection: Weak<RTCPeerConnection>,
        track: Arc<TrackLocalStaticRTP>,
        sender: Arc<RTCRtpSender>,
    );
    /// Stop capturing now, without waiting for the device.
    fn stop(&self);
    /// Stop capturing and wait for the device to close.
    fn close(&self) -> Closing<'_>;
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
    fn start(&self) -> Result<()> {
        Err(anyhow::anyhow!("no audio output"))
    }
    fn suspend(&self) {}
    fn receiving(&self) -> bool {
        false
    }
    fn settings(&self) -> AudioSettings {
        AudioSettings {
            volume: 100,
            muted: true,
        }
    }
    fn set_settings(&self, _settings: AudioSettings) {}
    fn set_cinema(&self, _cinema: bool) {}
    fn preference_updates(&self) -> watch::Receiver<Option<AudioSettings>> {
        // Nothing changes, and the channel stays open: a closed one would
        // end whoever waits on it together with other changes.
        static NEVER: LazyLock<watch::Sender<Option<AudioSettings>>> =
            LazyLock::new(|| watch::channel(None).0);
        NEVER.subscribe()
    }
    fn video_playout(&self, _forwarded: bool) -> Playout {
        Playout {
            delay: farwing_net::timing::PlayoutDelay {
                min: std::time::Duration::ZERO,
                max: std::time::Duration::ZERO,
            },
            nack_patience: std::time::Duration::ZERO,
        }
    }
    fn select_source(&self, _codec: &str, _rate: u32, _channels: u16) -> Option<u64> {
        None
    }
    fn select_forwarded(&self, _codec: &str, _rate: u32, _channels: u16) -> Option<u64> {
        None
    }
    fn end_forwarded(&self, _generation: u64) {}
    fn receive(&self, _generation: u64, _data: Bytes, _timestamp: u32, _sequence: u16) {}
    fn add_voice(&self) -> Result<Arc<dyn Voice>> {
        Err(anyhow::anyhow!("no audio output"))
    }
    fn close(&self) -> Closing<'_> {
        Box::pin(async {})
    }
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
    fn set_quality(&self, _quality: Quality) -> Result<()> {
        Ok(())
    }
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
    fn configure(&self, _encoding: Option<Encoding>) {}
    fn quality_updates(&self) -> watch::Receiver<Option<Quality>> {
        static NEVER: LazyLock<watch::Sender<Option<Quality>>> =
            LazyLock::new(|| watch::channel(None).0);
        NEVER.subscribe()
    }
    fn attach(
        &self,
        _workers: &SessionWorkers,
        _connection: Weak<RTCPeerConnection>,
        _track: Arc<TrackLocalStaticRTP>,
        _sender: Arc<RTCRtpSender>,
    ) {
    }
    fn stop(&self) {}
    fn close(&self) -> Closing<'_> {
        Box::pin(async {})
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
