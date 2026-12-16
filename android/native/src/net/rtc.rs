//! Single-picture, video-only adapter for the portable controller.
use super::{
    ControllerSessionInfo, ReceiverCounters, TransportChannel, account, offer_options,
    receiver_stats_frame, selected_network,
};
use crate::{
    control::ControlChannel,
    session::{self, SessionBody},
    video_receive,
};
use anyhow::{Context, Result, bail, ensure};
use farwing_client_core::{
    features::{
        network_control::{NetworkControl, relay_denied},
        stream_control::controller::{
            handshake::{HelloAttempt, HelloRetry},
            viewer::ViewerControl,
        },
    },
    media::desktop_tracks,
    protocol::peer::{self, channel},
    session::signal::{
        SignalRole, SignalSession,
        driver::{ControllerEndpoint, NetworkEvents},
        ice::NetworkEvent,
        identity::Local,
        negotiation::{ControlPurpose, build_session_start},
    },
};
use farwing_net::{
    channel::Channel,
    fct::ControlReceiver,
    nat,
    rtc::{
        SessionWorkers,
        controller::{ControllerPeer, IcePolicy, PeerState},
    },
};
use farwing_protocol::session::StreamSettings;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

struct Endpoint {
    peer: ControllerPeer,
    network: NetworkControl,
    receiver: ControlReceiver,
    workers: Arc<SessionWorkers>,
}

impl ControllerEndpoint for Endpoint {
    fn rtc(&self) -> &ControllerPeer {
        &self.peer
    }
    fn network_control(&self) -> NetworkControl {
        self.network.clone()
    }
    fn control_receiver(&self) -> ControlReceiver {
        self.receiver.clone()
    }
    async fn close(&self) -> Result<()> {
        self.workers.close().await;
        self.peer.core().close().await
    }
}

// The UI can cancel setup or viewing at any await, including before run_controller.
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.workers.shutdown.cancel();
    }
}

// Android does not request ACCESS_NETWORK_STATE. The driver still follows
// the ICE connection state and signaling reconnects without OS path hints.
struct Network;
impl NetworkEvents for Network {
    type Path = ();
    fn path(&self) {}
    async fn next(&mut self) -> NetworkEvent {
        std::future::pending().await
    }
}

fn ice_policy(force_relay: bool) -> IcePolicy {
    if force_relay {
        IcePolicy::Relay
    } else {
        IcePolicy::Auto
    }
}

// The common add_tracks helper includes a microphone and two Opus sections.
// Negotiate only the streams Android actually consumes, with the exact shared
// payload numbers and feedback parameters registered by ControllerPeer.
async fn add_video_tracks(peer: &ControllerPeer) -> Result<()> {
    use webrtc::rtp_transceiver::{
        RTCRtpTransceiverInit, rtp_codec::RTPCodecType,
        rtp_transceiver_direction::RTCRtpTransceiverDirection,
    };
    let primary = farwing_rtc_wire::VIDEO_CODECS
        .iter()
        .find(|c| c.mime_type.eq_ignore_ascii_case("video/H264"))
        .context("H.264 not registered")?
        .payload_type;
    let repair = farwing_rtc_wire::rtx_payload_type(primary).context("H.264 RTX not registered")?;
    for _ in desktop_tracks::VIDEO {
        let transceiver = peer
            .core()
            .connection
            .add_transceiver_from_kind(
                RTPCodecType::Video,
                Some(RTCRtpTransceiverInit {
                    direction: RTCRtpTransceiverDirection::Recvonly,
                    send_encodings: vec![],
                }),
            )
            .await?;
        let mut codecs = transceiver.receiver().await.get_parameters().await.codecs;
        codecs.retain(|codec| [primary, repair].contains(&codec.payload_type));
        ensure!(codecs.len() == 2, "missing H.264 or RTX");
        transceiver.set_codec_preferences(codecs).await?;
    }
    Ok(())
}

enum Event {
    Open(&'static str),
    Closed,
    Hello(peer::ReceivedHello),
    Session(Vec<u8>),
}

struct Channels {
    control: Channel,
    session: Channel,
    events: mpsc::Receiver<Event>,
}

async fn channels(peer: &ControllerPeer) -> Result<(Channels, ControlReceiver)> {
    let all = peer.core().open_channels().await?;
    let (tx, events) = mpsc::channel(128);
    let observe = |label: &'static str| -> Result<Channel> {
        let ch = all
            .iter()
            .find(|ch| ch.label() == label)
            .context("missing controller channel")?
            .clone();
        let opened = ch.downgrade();
        let opening = tx.clone();
        let fct = peer.core().control.clone();
        ch.on_open(Box::new(move || {
            Box::pin(async move {
                if let Some(channel) = opened.upgrade() {
                    let _ = opening.send(Event::Open(label)).await;
                    if label == channel::CONTROL {
                        fct.set_control_stream(channel.id(), true);
                    }
                }
            })
        }));
        let closed = tx.clone();
        ch.on_close(Box::new(move || {
            let closed = closed.clone();
            Box::pin(async move {
                let _ = closed.send(Event::Closed).await;
            })
        }));
        Ok(ch)
    };
    let control = observe(channel::CONTROL)?;
    let session = observe(channel::SESSION)?;
    let messages = tx.clone();
    session.on_message(Box::new(move |data| {
        let messages = messages.clone();
        Box::pin(async move {
            let _ = messages.send(Event::Session(data.to_vec())).await;
        })
    }));
    let stream = control.downgrade();
    let receiver: ControlReceiver = Arc::new(move |id, data| {
        if stream
            .upgrade()
            .is_some_and(|ch| ch.is_open() && ch.id() == id)
            && let Some(hello) = peer::decode_hello(data)?
        {
            tx.try_send(Event::Hello(hello))
                .map_err(|_| anyhow::anyhow!("HELLO queue unavailable"))?;
        }
        Ok(())
    });
    Ok((
        Channels {
            control,
            session,
            events,
        },
        receiver,
    ))
}

type Report = std::sync::mpsc::Sender<Result<ControllerSessionInfo, String>>;

pub async fn controller_connect(
    server: String,
    token: String,
    data_dir: Option<PathBuf>,
    target_device_id: String,
    display: (u32, u32),
    stream: StreamSettings,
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
    stream: StreamSettings,
    sender: &Report,
) -> Result<()> {
    let api = account(server, token, data_dir.as_deref()).await?;
    let identity = api.identity().context("设备尚未注册")?.clone();
    let purpose = ControlPurpose::Viewing;
    let options = offer_options(display, stream);
    let settings = options.stream.context("missing stream offer")?;
    let start = build_session_start(&identity.device_id, options, purpose, "")?;
    let (ticket, _) = api
        .create_session(target, purpose.wire(), false, "")
        .await?;
    let sid = ticket
        .session_id
        .clone()
        .context("missing server session")?;
    let mut signal = SignalSession::connect(
        ticket,
        SignalRole::Controller,
        &CancellationToken::new(),
        None,
        async |_| Ok(api.server().clone()),
    )
    .await?;
    let info = signal.start_controller(Local::new(identity), start).await?;
    ensure!(
        info.session_id == sid && info.binding.peer_device == target,
        "被控端与所选设备不匹配"
    );
    let peer = ControllerPeer::new(
        info.ice_servers.clone(),
        ice_policy(info.force_relay),
        nat::Config {
            aggressive_punching: false,
            port_mapping: false,
            discovery: Arc::new(nat::Discovery::new(|| None)),
        },
    )
    .await?;
    add_video_tracks(&peer).await?;
    let (channels, receiver) = channels(&peer).await?;
    let network = NetworkControl::new();
    network.configure(
        info.force_relay,
        info.force_relay,
        peer.has_relay(),
        relay_denied(&info.relay),
    );
    let endpoint = Endpoint {
        peer,
        network,
        receiver,
        workers: SessionWorkers::new(),
    };
    let counters = Arc::new(ReceiverCounters::default());
    let video =
        video_receive::subscribe(&endpoint.peer, &endpoint.workers, display, counters.clone());
    signal.negotiate(&info, &endpoint, None).await?;
    let (shutdown, closing) = oneshot::channel();
    let drive = signal.run_controller(&endpoint, info, Network, closing);
    tokio::pin!(drive);
    let control = Arc::new(ControlChannel::new());
    let transport = Arc::new(TransportChannel::default());
    let ui = ControllerSessionInfo {
        video: Some(video),
        counters,
        transport: transport.clone(),
        control: Some(control.clone()),
    };
    let view = channels.view(&endpoint, &control, &transport, settings, ui, sender);
    let result = tokio::select! {
        result = &mut drive => result,
        result = view => {
            let _ = shutdown.send(());
            result.and(drive.await)
        }
    };
    control.disconnected();
    result
}

fn viewer() -> ViewerControl {
    let mut viewer = ViewerControl::new(peer::hello(&[peer::feature::CLIPBOARD]));
    // Keep the startup capture distinct from the UI’s first turn (1) and stream request (2).
    viewer.next_sequence = i64::from(u32::MAX);
    viewer
}

// The first capture uses the viewer sequence before handing the session to
// the UI. Afterwards, odd IDs belong to turns and even IDs to stream changes.
fn receive_session(
    bytes: &[u8],
    viewer: &mut ViewerControl,
    capture: Option<u32>,
    control: &ControlChannel,
    transport: &TransportChannel,
) -> Result<bool> {
    let Some(received) = session::decode(bytes)? else {
        control.absorb(bytes);
        return Ok(false);
    };
    let captured = received.response && capture == Some(received.request_id);
    if let Some(SessionBody::Displays(list)) = received.body {
        viewer.apply_displays(list);
        return Ok(captured);
    }
    if captured {
        let reason = received.error.map(|e| e.reason).unwrap_or_default();
        bail!("被控端未能启动画面：{reason}");
    }
    if received.request_id % 2 == 0 {
        transport.absorb_frame(received);
    } else {
        control.absorb_session(received);
    }
    Ok(false)
}

// Keep the permission reader live even while the FCT input window is full.
// Releases must still pass when the host has just revoked the turn.
async fn send_inputs(
    endpoint: &Endpoint,
    channel: &Channel,
    control: &Arc<ControlChannel>,
    mut queue: mpsc::UnboundedReceiver<Vec<u8>>,
) -> Result<()> {
    use crate::control::State;
    use farwing_client_core::protocol::input::{self, InputKind, Key, MouseButton};
    let fct = &endpoint.peer.core().control;
    while let Some(frame) = queue.recv().await {
        let release = matches!(
            input::decode(&frame)?.and_then(|msg| msg.kind),
            Some(
                InputKind::Key(Key { down: false, .. })
                    | InputKind::MouseButton(MouseButton { down: false, .. })
            )
        );
        let current = control.clone();
        let valid = Arc::new(move || release || current.state() == State::Holding);
        if !valid() {
            continue;
        }
        let send = async {
            if !release {
                fct.wait_input_capacity().await?;
            }
            fct.send_input(channel.id(), frame, valid.clone(), release)
                .await
        };
        let result = tokio::time::timeout(Duration::from_secs(3), send).await;
        if valid() {
            result.context("键鼠消息发送超时")??;
        }
    }
    Ok(())
}

impl Channels {
    async fn view(
        mut self,
        endpoint: &Endpoint,
        control: &Arc<ControlChannel>,
        transport: &TransportChannel,
        settings: StreamSettings,
        ui: ControllerSessionInfo,
        sender: &Report,
    ) -> Result<()> {
        let (outgoing, mut requests) = mpsc::unbounded_channel();
        *transport.held.lock().unwrap() = Some(settings);
        *transport.outgoing.lock().unwrap() = Some(outgoing.clone());
        control.bind_session(outgoing);
        let (input, inputs) = mpsc::unbounded_channel();
        control.bind_input(input);
        let input_writer = send_inputs(endpoint, &self.control, control, inputs);
        tokio::pin!(input_writer);
        let fct = &endpoint.peer.core().control;
        let mut viewer = viewer();
        let mut retry = HelloRetry::default();
        let mut ready = Some(ui);
        let mut capture = None;
        let mut heartbeat = tokio::time::interval(Duration::from_millis(15));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let startup = tokio::time::sleep(Duration::from_secs(30));
        tokio::pin!(startup);
        loop {
            viewer
                .set_transport_connected(endpoint.peer.connection_state() == PeerState::Connected);
            tokio::select! {
                _ = &mut startup, if ready.is_some() => bail!("等待被控端开始传送画面超时"),
                _ = heartbeat.tick(), if ready.is_none() => control.heartbeat(),
                _ = retry.tick(viewer.handshake.status()) => {
                    match retry.attempt(viewer.transport_connected()) {
                        HelloAttempt::Send(_) => {
                            if let Some(frame) = viewer.hello_request(None) {
                                fct.send_control(&self.control, frame).await?;
                            }
                        }
                        HelloAttempt::TimedOut => bail!("被控端握手超时"),
                        HelloAttempt::Wait => {}
                    }
                }
                result = &mut input_writer => return result,
                Some(frame) = requests.recv() => {
                    if let Err(error) = self.session.send_all([frame.into()], || true).await {
                        transport.fail("会话消息发送失败。");
                        return Err(error.into());
                    }
                }
                event = self.events.recv() => match event.context("会话已断开")? {
                    Event::Closed => bail!("会话已断开"),
                    Event::Open(label) => { viewer.set_channel_open(label, true); }
                    Event::Hello(hello) => {
                        if let Some(reply) = viewer.receive_hello(hello) {
                            fct.send_control(&self.control, reply).await?;
                        }
                        control.set_clipboard_support(viewer.handshake.status().connected
                            && viewer.handshake.peer().is_some_and(|hello| hello.has(peer::feature::CLIPBOARD)));
                    }
                    Event::Session(bytes) => {
                        if receive_session(&bytes, &mut viewer, capture, control, transport)? {
                            capture = None;
                            let ui = ready.take().context("duplicate capture reply")?;
                            self.report_stats(endpoint, ui.counters.clone());
                            if sender.send(Ok(ui)).is_err() { return Ok(()); }
                        }
                    }
                }
            }
            if ready.is_some()
                && capture.is_none()
                && let Some(screen) = viewer.first_screen()
            {
                // Pin the picture to our single subscribed track, even on multi-screen hosts.
                let (seq, frame) = viewer.request(SessionBody::Capture(session::CaptureControl {
                    screen_id: screen,
                    start: true,
                    track: Some(0),
                }));
                capture = Some(session::request_id(seq));
                self.session.send_all([frame.into()], || true).await?;
            }
        }
    }

    fn report_stats(&self, endpoint: &Endpoint, counters: Arc<ReceiverCounters>) {
        let channel = self.session.clone();
        let pc = endpoint.peer.core().connection.clone();
        endpoint.workers.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let stats = counters.snapshot();
                let network = selected_network(&pc).await;
                let fps = stats.as_ref().map_or(0.0, |s| s.render_fps);
                *counters.hud.lock().unwrap() = format!("{network}\n显示 {fps:.0} fps");
                if let Some(stats) = stats
                    && channel
                        .send_all([receiver_stats_frame(&stats).into()], || true)
                        .await
                        .is_err()
                {
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn force_relay_limits_the_local_ice_policy() {
        assert_eq!(ice_policy(true), IcePolicy::Relay);
        assert_eq!(ice_policy(false), IcePolicy::Auto);
    }

    #[tokio::test]
    async fn android_sdp_is_video_only_and_uses_shared_control_transport() -> Result<()> {
        let peer = ControllerPeer::loopback().await?;
        add_video_tracks(&peer).await?;
        let _routes = channels(&peer).await?;
        let sdp = peer.core().offer(false, desktop_tracks::AUDIO).await?;
        assert!(farwing_net::rtc::negotiation::negotiated_mixed_kcp_version(&sdp)?.is_some());
        assert!(!sdp.contains("m=audio"));
        let sections = sdp
            .lines()
            .filter(|line| line.starts_with("m=video "))
            .collect::<Vec<_>>();
        assert_eq!(sections.len(), desktop_tracks::VIDEO.len());
        assert!(
            sections.iter().all(|line| line.ends_with(" 98 99")),
            "{sections:?}"
        );
        assert!(sdp.contains("H264/90000") && sdp.contains("apt=98"));
        peer.core().close().await
    }
}
#[cfg(test)]
mod loopback;
