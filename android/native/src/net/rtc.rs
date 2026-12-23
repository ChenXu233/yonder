//! Android's `ConnectionPeer`: the shared controller on the phone.
//!
//! HELLO and feature negotiation, the capture request, stream requests, the
//! control turn and input delivery all live in `farwing_client_core`. This
//! module supplies the phone's devices (a MediaCodec H.264 decoder, the touch
//! surface) and the static hooks the shared controller needs.

use super::{
    ControllerSessionInfo, SessionStartOptions, TransportChannel, account,
    control_preferences_with, decode_geometry, media_options,
};
use crate::control::ControlChannel;
use anyhow::{Context, Result};
use farwing_client_core::{
    account::{api::RealtimeTicket, feature_ability::FeaturePolicy},
    features::stream_control::controller::handle::{
        ControlEndpoints, StreamControlHandle, endpoints,
    },
    media::{ConnectionMediaProfile, LocalDisplayInfo, TransportChoice},
    protocol::peer,
    session::{
        controller::{
            channels,
            connection::{ConnectionPeer, Connections, ControllerConnection, MediaSupport},
            peer::SessionPeer,
        },
        signal::{
            SignalRole, SignalSession, driver::NetworkEvents, ice::NetworkEvent, identity::Local,
            negotiation::ControlPurpose,
        },
    },
    transport::nat::NetworkProfile,
};
use farwing_net::{nat, rtc::ConnectionCore};
use farwing_protocol::{realtime::IceServer, session::Codec};
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// What the static `ConnectionPeer` hooks cannot take as arguments: the phone
/// screen the session views, the server the ticket belongs to, and where the
/// app keeps its data. A phone has one controller session open at a time.
static DISPLAY: Mutex<(u32, u32)> = Mutex::new((0, 0));
static SERVER: Mutex<Option<farwing_client_core::account::server::ServerConfig>> = Mutex::new(None);
static DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The clipboard device of the session being created: `create` binds it to the
/// shared stream controls before `connect` hands it to the UI's adapter.
static CLIPBOARD: Mutex<Option<crate::clipboard::Clipboard>> = Mutex::new(None);

/// Clears the clipboard device slot when `connect` ends, on every path: the
/// clipboard watcher thread stops once no clone is left.
struct ClipboardSlot;

impl Drop for ClipboardSlot {
    fn drop(&mut self) {
        if let Ok(mut slot) = CLIPBOARD.lock() {
            *slot = None;
        }
    }
}

static AUDIO: Mutex<Option<crate::audio::AudioDevices>> = Mutex::new(None);

struct AudioSlot;

impl Drop for AudioSlot {
    fn drop(&mut self) {
        if let Ok(mut slot) = AUDIO.lock() {
            *slot = None;
        }
    }
}

/// The shared controller peer, bound to the phone's own devices.
pub struct AndroidPeer {
    session: SessionPeer,
}

impl AsRef<SessionPeer> for AndroidPeer {
    fn as_ref(&self) -> &SessionPeer {
        &self.session
    }
}

/// Android requests no `ACCESS_NETWORK_STATE`. The driver still follows the
/// ICE connection state and the signalling reconnects without OS path hints.
struct AndroidNetwork;

impl NetworkEvents for AndroidNetwork {
    type Path = ();
    fn path(&self) {}
    async fn next(&mut self) -> NetworkEvent {
        std::future::pending().await
    }
}

fn nat_config() -> nat::Config {
    nat::Config {
        aggressive_punching: false,
        port_mapping: false,
        discovery: Arc::new(nat::Discovery::new(|| None)),
    }
}

impl ConnectionPeer for AndroidPeer {
    fn sessions() -> &'static Connections<Self> {
        static SESSIONS: LazyLock<Connections<AndroidPeer>> = LazyLock::new(Connections::default);
        &SESSIONS
    }

    fn network() -> &'static NetworkProfile {
        static NETWORK: LazyLock<NetworkProfile> = LazyLock::new(|| {
            NetworkProfile::new(
                || {
                    DATA_DIR
                        .lock()
                        .ok()
                        .and_then(|dir| dir.clone())
                        .context("Android has no data directory yet")
                },
                || None,
            )
        });
        &NETWORK
    }

    fn local_display() -> Result<LocalDisplayInfo> {
        let (width, height) = *DISPLAY
            .lock()
            .map_err(|_| anyhow::anyhow!("display lock poisoned"))?;
        Ok(LocalDisplayInfo {
            width,
            height,
            refresh_hz: 60,
        })
    }

    fn network_events() -> impl NetworkEvents<Path: Sync> + 'static {
        AndroidNetwork
    }

    async fn connect_signal(
        room: RealtimeTicket,
        cancel: &CancellationToken,
    ) -> Result<SignalSession> {
        let server = SERVER
            .lock()
            .ok()
            .and_then(|server| server.clone())
            .context("no server configuration for signalling")?;
        SignalSession::connect(
            room,
            SignalRole::Controller,
            cancel,
            None,
            async move |_| Ok(server),
        )
        .await
    }

    async fn create(
        servers: Vec<IceServer>,
        transport: TransportChoice,
        profile: ConnectionMediaProfile,
    ) -> Result<Self> {
        let peer = SessionPeer::with_channels(
            servers,
            transport,
            nat_config(),
            async move |core: &ConnectionCore, performance| {
                let channels = core.open_channels().await?;
                let clipboard = CLIPBOARD
                    .lock()
                    .ok()
                    .and_then(|slot| slot.clone())
                    .context("clipboard device not prepared")?;
                let audio = AUDIO
                    .lock()
                    .ok()
                    .and_then(|slot| slot.clone())
                    .context("audio device not prepared")?;
                let mut hello_features = vec![
                    peer::feature::CLIPBOARD,
                    peer::feature::DISPLAY_CONFIG,
                    peer::feature::DISPLAY_VIRTUAL,
                    peer::feature::FILES,
                ];
                if clipboard.files_enabled() {
                    hello_features.push(peer::feature::CLIPBOARD_FILES);
                }
                let mut endpoints = ControlEndpoints::watching();
                endpoints.clipboard = Arc::new(clipboard);
                endpoints.audio = audio.playback_endpoint();
                endpoints.microphone = audio.microphone_endpoint();
                endpoints.local = Arc::new(AndroidLocal);
                let (control, messages, replies) = StreamControlHandle::new(
                    profile,
                    performance,
                    endpoints,
                    peer::hello(&hello_features),
                );
                Ok(channels::bind(
                    core,
                    channels,
                    control.clone(),
                    messages,
                    replies,
                    Arc::new(()),
                ))
            },
        )
        .await?;
        Ok(Self { session: peer })
    }

    fn media_support(profile: ConnectionMediaProfile, hdr_requested: bool) -> Result<MediaSupport> {
        media_support(profile, hdr_requested)
    }
}

static DECODE_OPTS: Mutex<(bool, bool)> = Mutex::new((true, false));
static CODEC_PREF: Mutex<farwing_client_core::media::CodecPreference> =
    Mutex::new(farwing_client_core::media::CodecPreference::Auto);

/// Device hooks the shared stream controls query for codec/HDR/capability names.
struct AndroidLocal;

impl endpoints::Local for AndroidLocal {
    fn any_hdr(&self) -> bool {
        crate::capabilities::display_hdr()
    }

    fn codec_preference(&self) -> farwing_client_core::media::CodecPreference {
        CODEC_PREF.lock().map(|v| *v).unwrap_or_default()
    }

    fn capability_label(&self, capability: &str) -> &'static str {
        match capability {
            "view" => "观看画面",
            "audio" => "声音",
            "control" => "键鼠控制",
            "clipboard" => "剪贴板",
            "files" => "文件传输",
            "display" => "显示设置",
            "microphone" => "麦克风",
            "annotation" => "协作画笔",
            "camera" => "摄像头",
            "listen" => "收听被控麦克风",
            _ => "此功能",
        }
    }

    fn pointer_color(&self) -> u32 {
        0
    }
}

/// Decoders this phone actually implements, filtered by the session codec
/// preference and the user's 10-bit / software-444 toggles.
/// Clone of the session clipboard handle for live sync toggles and file offers.
#[cfg(test)]
pub(crate) fn set_test_clipboard(cb: Option<crate::clipboard::Clipboard>) {
    if let Ok(mut slot) = CLIPBOARD.lock() {
        *slot = cb;
    }
}

pub fn clipboard() -> Option<crate::clipboard::Clipboard> {
    CLIPBOARD.lock().ok().and_then(|slot| slot.clone())
}

pub(crate) fn media_support(
    profile: ConnectionMediaProfile,
    _hdr_requested: bool,
) -> Result<MediaSupport> {
    let (width, height) =
        decode_geometry((profile.local_display.width, profile.local_display.height));
    let (allow_10bit, lossless444) = DECODE_OPTS.lock().map(|v| *v).unwrap_or((true, false));
    let mut decoders = crate::capabilities::media_decoders(width, height, allow_10bit, lossless444);
    decoders.retain(|d| {
        let codec = match d.codec {
            Codec::H264 => farwing_client_core::media::VideoCodec::H264,
            Codec::Hevc => farwing_client_core::media::VideoCodec::H265,
            Codec::Av1 => farwing_client_core::media::VideoCodec::Av1,
        };
        profile.codec.accepts(codec)
    });
    if decoders.is_empty() {
        decoders = crate::capabilities::media_decoders(width, height, false, false);
        decoders.retain(|d| d.codec == Codec::H264 && !d.chroma444 && !d.bit10);
    }
    Ok(MediaSupport {
        decoders,
        display_hdr: crate::capabilities::display_hdr(),
    })
}

type Report = std::sync::mpsc::Sender<Result<ControllerSessionInfo, String>>;

pub async fn controller_connect(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    target_device_id: String,
    display: (u32, u32),
    opts: SessionStartOptions,
    audio: crate::audio::AudioDevices,
    sender: Report,
) {
    if let Err(error) = connect(
        &server,
        &token,
        data_dir,
        &target_device_id,
        display,
        opts,
        audio,
        &sender,
    )
    .await
    {
        if sender.send(Err(format!("{error:#}"))).is_err() {
            log::warn!("controller ended: {error:#}");
        }
    }
}

async fn connect(
    server: &str,
    token: &str,
    data_dir: Option<PathBuf>,
    target: &str,
    display: (u32, u32),
    opts: SessionStartOptions,
    audio: crate::audio::AudioDevices,
    sender: &Report,
) -> Result<()> {
    let stream = opts.stream;
    let api = account(server, token, data_dir.as_deref()).await?;
    let identity = api.identity().context("设备尚未注册")?.clone();
    let purpose = ControlPurpose::Viewing;

    // The shared peer's static hooks read these; one session at a time.
    if let Ok(mut slot) = DISPLAY.lock() {
        *slot = display;
    }
    if let Ok(mut slot) = SERVER.lock() {
        *slot = Some(api.server().clone());
    }
    if let Ok(mut slot) = DATA_DIR.lock() {
        *slot = data_dir.clone();
    }
    if let Ok(mut slot) = CLIPBOARD.lock() {
        *slot = Some(crate::clipboard::Clipboard::with_options(
            opts.clipboard_sync,
            opts.clipboard_files,
        ));
    }
    let _clipboard_slot = ClipboardSlot;
    if let Ok(mut slot) = AUDIO.lock() {
        *slot = Some(audio.clone());
    }
    let _audio_slot = AudioSlot;

    let options = media_options(stream);
    if let Ok(mut slot) = DECODE_OPTS.lock() {
        *slot = (opts.ten_bit, opts.lossless444);
    }
    if let Ok(mut slot) = CODEC_PREF.lock() {
        *slot = options.codec;
    }
    let profile = options.resolve(LocalDisplayInfo {
        width: display.0,
        height: display.1,
        refresh_hz: 60,
    })?;
    let preferences = control_preferences_with(stream, opts.clipboard_sync, opts.clipboard_files);
    let ticket = api
        .create_session(target, purpose.wire(), false, "")
        .await?
        .0;
    let signal = SignalSession::connect(
        ticket,
        SignalRole::Controller,
        &CancellationToken::new(),
        None,
        async |_| Ok(api.server().clone()),
    )
    .await?;
    let cancel = CancellationToken::new();
    let mut connection = ControllerConnection::<AndroidPeer>::establish_on(
        signal,
        Local::new(identity),
        profile,
        FeaturePolicy::direct(),
        options.transport,
        Some(preferences),
        audio.settings(),
        None,
        &cancel,
        purpose,
        "",
    )
    .await?;

    let handle = connection.stream_control_handle();
    // The shared viewing flow activates the capture itself; here it is the
    // phone's task: wait for the host's display list, then ask it to send the
    // screen this viewer shows.
    let screen = handle.wait_initial_screen().await?;
    handle.set_viewing_enabled(true);
    handle.set_screen_capture(screen, true).await?;

    let clipboard = CLIPBOARD
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .context("clipboard device not prepared")?;
    let control = Arc::new(ControlChannel::new(handle.clone(), clipboard));
    let transport = Arc::new(TransportChannel::new(handle.clone()));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    transport.set_shutdown_sender(shutdown_tx);

    let input = connection.prepare_video().await?;
    let (videos, initial_video) = crate::video_tracks::VideoTrackManager::new(
        connection.session_peer(),
        handle.clone(),
        display,
        crate::video_tracks::InitialTrack {
            ssrc: input.track.ssrc,
            track_index: input.index,
            codec: input.codec,
            screen_id: screen,
        },
        opts.ten_bit,
        opts.lossless444,
    );
    connection
        .start_video(input.track.ssrc, videos.initial_frame_sink(), None)
        .await?;
    transport.set_track(input.codec, input.index);
    audio.focus_audio();
    let counters = initial_video.counters.clone();
    // The HUD's live readout: the route actually in use, and the frames the
    // shared monitor says the UI shows.
    let hud_counters = counters.clone();
    let hud_performance = initial_video.performance.clone();
    let hud_rtc = connection.session_peer().rtc.core().connection.clone();
    // Guard binding lives to scope end and aborts `hud_task` if this future is aborted.
    let _hud_task = AbortTaskOnDrop(tokio::spawn(async move {
        use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if matches!(
                hud_rtc.connection_state(),
                RTCPeerConnectionState::Closed | RTCPeerConnectionState::Failed
            ) {
                break;
            }
            let network = super::selected_network(&hud_rtc).await;
            let fps = hud_performance.snapshot().render_fps;
            if let Ok(mut hud) = hud_counters.hud.lock() {
                *hud = format!("{network}\n显示 {fps:.0} fps");
            }
        }
    }));
    let videos_for_cleanup = videos.clone();
    let ui = ControllerSessionInfo {
        video: Some(initial_video.video),
        videos,
        counters,
        transport,
        control: Some(control),
        performance: initial_video.performance.clone(),
    };
    if sender.send(Ok(ui)).is_err() {
        connection.close().await?;
        return Ok(());
    }
    let result = connection.keep_alive(shutdown_rx).await;
    videos_for_cleanup.shutdown();
    result?;
    Ok(())
}

/// Aborts the inner task when dropped (including when an outer `session_task`
/// awaiting `keep_alive` is aborted on `ControllerApp::Drop`, where a bare
/// `JoinHandle` would otherwise detach and leave the HUD loop running).
struct AbortTaskOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortTaskOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
