//! Exercise the Android control adapter without an account, display or decoder.
use super::*;
use farwing_client_core::protocol::host_event;
use farwing_net::rtc::negotiation::negotiated_mixed_kcp_version;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

#[tokio::test]
async fn loopback_hello_capture_and_explicit_turn() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(15), exchange()).await?
}

async fn exchange() -> Result<()> {
    let peer = ControllerPeer::loopback().await?;
    let host = ControllerPeer::loopback().await?;
    let mut local = peer.local_ice_candidates();
    let mut remote = host.local_ice_candidates();
    add_video_tracks(&peer).await?;
    let (channels, receiver) = channels(&peer).await?;
    let (opened, mut opened_rx) = mpsc::unbounded_channel();
    let (requests, mut requests_rx) = mpsc::unbounded_channel();
    let fct = host.core().control.clone();
    host.core().on_channel(Box::new(move |ch| {
        let opened = opened.clone();
        let fct = fct.clone();
        if ch.label() == channel::SESSION {
            let requests = requests.clone();
            ch.on_message(Box::new(move |data| {
                let _ = requests.send(data);
                Box::pin(async {})
            }));
        }
        let weak = ch.downgrade();
        ch.on_open(Box::new(move || {
            if let Some(ch) = weak.upgrade() {
                if ch.label() == channel::CONTROL {
                    fct.set_control_stream(ch.id(), true);
                }
                let _ = opened.send(ch);
            }
            Box::pin(async {})
        }));
        Box::pin(async {})
    }));
    let (hellos, mut hello_rx) = mpsc::unbounded_channel();
    let offer = peer.core().offer(false, desktop_tracks::AUDIO).await?;
    let fct = negotiated_mixed_kcp_version(&offer)?;
    host.core()
        .connection
        .set_remote_description(RTCSessionDescription::offer(offer)?)
        .await?;
    let answer = host
        .core()
        .answer(&desktop_tracks::answer_streams(), fct)
        .await?;
    host.core().activate_control(
        fct,
        Arc::new(move |_, data| {
            if let Some(hello) = peer::decode_hello(data)? {
                let _ = hellos.send(hello);
            }
            Ok(())
        }),
    )?;
    peer.set_remote_answer(answer, false, receiver.clone())
        .await?;
    while let Some(candidate) = local.recv().await? {
        host.add_remote_candidate(candidate).await?;
    }
    while let Some(candidate) = remote.recv().await? {
        peer.add_remote_candidate(candidate).await?;
    }
    let endpoint = Endpoint {
        peer,
        receiver,
        workers: SessionWorkers::new(),
        network: NetworkControl::new(),
    };
    let control = Arc::new(ControlChannel::new());
    let transport = Arc::new(TransportChannel::default());
    let ui = ControllerSessionInfo {
        video: None,
        counters: Arc::default(),
        transport: transport.clone(),
        control: Some(control.clone()),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let view = channels.view(
        &endpoint,
        &control,
        &transport,
        crate::prefs::default_stream(),
        ui,
        &tx,
    );
    let verify = async {
        let mut business = None;
        let mut input = None;
        while business.is_none() || input.is_none() {
            let ch = opened_rx.recv().await.context("missing channel")?;
            match ch.label() {
                channel::CONTROL => input = Some(ch),
                channel::SESSION => business = Some(ch),
                _ => {}
            }
        }
        let business = business.unwrap();
        let hello = hello_rx.recv().await.context("missing FCT HELLO")?;
        assert!(!hello.response && hello.hello.has(peer::feature::CLIPBOARD));
        assert_eq!(hello.hello.features.len(), 1);
        let displays = |track| {
            SessionBody::Displays(session::Displays {
                revision: 1,
                active: 9,
                displays: vec![session::Display {
                    id: 9,
                    width: 640,
                    height: 360,
                    track,
                    ..Default::default()
                }],
            })
        };
        // SESSION can beat the HELLO response on FCT.
        let grants =
            host_event::encode_permissions(vec![farwing_protocol::caps::CONTROL.to_owned()]);
        business
            .send_all([grants.into(), session::push(displays(-1)).into()], || true)
            .await?;
        let reply = peer::hello_response(&peer::hello(&[]), hello.request_id);
        host.core()
            .control
            .send_control(&input.unwrap(), reply)
            .await?;
        let frame = requests_rx.recv().await.context("missing capture")?;
        let request = session::decode(&frame)?.unwrap();
        assert!(matches!(
            request.body,
            Some(SessionBody::Capture(session::CaptureControl {
                screen_id: 9,
                start: true,
                track: Some(0)
            }))
        ));
        let response = session::response(request.request_id, displays(0));
        business.send_all([response.into()], || true).await?;
        let ui = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5)))
            .await??
            .unwrap();
        let turn = ui.control.unwrap();
        assert!(turn.permissions_known() && turn.granted());
        assert_eq!(turn.state(), crate::control::State::Viewing);
        assert!(turn.take());
        let frame = requests_rx.recv().await.context("missing turn request")?;
        let request = session::decode(&frame)?.unwrap();
        assert!(matches!(
            request.body,
            Some(SessionBody::ControlTurn(session::TurnRequest {
                take: true,
                ask: false,
                ..
            }))
        ));
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        result = view => { result?; bail!("view ended before control handshake") },
        result = verify => result?,
    }
    endpoint.close().await?;
    host.core().close().await
}
