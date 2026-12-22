//! Android's `ConnectionPeer`: the shared controller on the phone.
//!
//! HELLO and feature negotiation, the capture request, stream requests, the
//! control turn and input delivery all live in `farwing_client_core`. This
//! module supplies the phone's devices (a MediaCodec H.264 decoder, the touch
//! surface) and the static hooks the shared controller needs.

use super::{
    ControllerSessionInfo, ReceiverCounters, TransportChannel, account, control_preferences,
    decode_geometry, media_options,
};
use crate::{control::ControlChannel, video_receive};
use anyhow::{Context, Result};
use farwing_client_core::{
    account::{api::RealtimeTicket, feature_ability::FeaturePolicy},
    features::stream_control::controller::handle::{ControlEndpoints, StreamControlHandle},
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
use farwing_net::{
    nat,
    rtc::{ConnectionCore, VideoFrameSink},
};
use farwing_protocol::{
    realtime::IceServer,
    session::{Codec, Decoder},
};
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
                let mut endpoints = ControlEndpoints::watching();
                endpoints.clipboard = Arc::new(clipboard);
                let (control, messages, replies) = StreamControlHandle::new(
                    profile,
                    performance,
                    endpoints,
                    peer::hello(&[peer::feature::CLIPBOARD]),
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

/// The H.264 decoder this phone offers: MediaCodec in 4:2:0 8-bit, opened for
/// the screen geometry the host is allowed to encode.
pub(crate) fn media_support(
    profile: ConnectionMediaProfile,
    _hdr_requested: bool,
) -> Result<MediaSupport> {
    let (width, height) =
        decode_geometry((profile.local_display.width, profile.local_display.height));
    let mut decoders = vec![Decoder {
        codec: Codec::H264,
        chroma444: false,
        bit10: false,
        width,
        height,
        hardware: true,
        av1_visible_size: false,
    }];
    // H.265 and AV1 where the phone's MediaCodec says it decodes this size.
    #[cfg(target_os = "android")]
    decoders.extend(crate::media_codec::extra_decoders(width, height));
    Ok(MediaSupport {
        decoders,
        display_hdr: false,
    })
}

type Report = std::sync::mpsc::Sender<Result<ControllerSessionInfo, String>>;

pub async fn controller_connect(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    target_device_id: String,
    display: (u32, u32),
    stream: farwing_protocol::session::StreamSettings,
    sender: Report,
) {
    if let Err(error) = connect(
        &server,
        &token,
        data_dir,
        &target_device_id,
        display,
        stream,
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
    stream: farwing_protocol::session::StreamSettings,
    sender: &Report,
) -> Result<()> {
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
        *slot = Some(crate::clipboard::Clipboard::new());
    }
    let _clipboard_slot = ClipboardSlot;

    let options = media_options(stream);
    let profile = options.resolve(LocalDisplayInfo {
        width: display.0,
        height: display.1,
        refresh_hz: 60,
    })?;
    let preferences = control_preferences(stream);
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
        farwing_client_core::media::audio::AudioSettings {
            volume: 0,
            muted: true,
        },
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

    let counters = Arc::new(ReceiverCounters::default());
    let clipboard = CLIPBOARD
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .context("clipboard device not prepared")?;
    let control = Arc::new(ControlChannel::new(handle.clone(), clipboard));
    let transport = Arc::new(TransportChannel::new(handle.clone()));

    let input = connection.prepare_video().await?;
    let (frames, incoming) = tokio::sync::mpsc::unbounded_channel();
    let rtc = connection.session_peer().rtc.core().connection.clone();
    let video = video_receive::subscribe(
        incoming,
        rtc,
        display,
        input.codec,
        counters.clone(),
        input.performance.clone(),
    );
    connection
        .start_video(input.track.ssrc, VideoFrameSink::Async(frames), None)
        .await?;
    // The HUD's live readout: the route actually in use, and the frames the
    // shared monitor says the UI shows.
    let hud_counters = counters.clone();
    let hud_performance = input.performance.clone();
    let hud_rtc = connection.session_peer().rtc.core().connection.clone();
    let hud_task = tokio::spawn(async move {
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
    });
    let ui = ControllerSessionInfo {
        video: Some(video),
        counters,
        transport,
        control: Some(control),
        performance: input.performance.clone(),
    };
    if sender.send(Ok(ui)).is_err() {
        hud_task.abort();
        connection.close().await?;
        return Ok(());
    }
    let (_shutdown, shutdown) = oneshot::channel::<()>();
    let result = connection.keep_alive(shutdown).await;
    hud_task.abort();
    result?;
    Ok(())
}
