//! Both production peers, with no device capture or external ICE servers.
use super::*;
use crate::features::stream_control::publisher;
use crate::protocol::peer::{self, channel, feature};
use anyhow::Context;
use farwing_net::channel::Channel;
use farwing_net::fct::ControlReceiver;
use farwing_net::rtc::{
    controller::{ControllerPeer, PeerState},
    negotiation::{from_candidate_init, to_candidate_init},
    receive, uplink,
};
use farwing_net::send;
use farwing_protocol::realtime::network;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use webrtc::ice_transport::ice_gathering_state::RTCIceGatheringState;

fn controls() -> (ControlReceiver, mpsc::UnboundedReceiver<Vec<u8>>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        Arc::new(move |_, data| {
            tx.send(data.to_vec())?;
            Ok(())
        }),
        rx,
    )
}

async fn exchange() -> Result<()> {
    let transport = Transport::for_owner(
        Arc::new(|| true),
        CancellationToken::new(),
        initial_bounds(VideoConfig::default(), None),
        send::Config {
            network_floor: 250_000,
            startup_ceiling: 1_500_000,
            probe_timer: None,
        },
    );
    let (mut settings, nat) = ConnectionCore::loopback_settings();
    settings.enable_sender_rtx(true);
    settings.enable_sender_rsfec(true);
    let negotiated = format::Negotiated::deferred();
    let (host, mut local) =
        Connection::open_with(&transport, None, &negotiated, nat, Vec::new(), false, |s| {
            *s = settings
        })
        .await?;
    let controller = ControllerPeer::loopback().await?;
    let viewer = controller.core();
    let _tracks =
        receive::add_tracks(viewer, desktop_tracks::AUDIO, desktop_tracks::VIDEO.len()).await?;
    for id in [desktop_tracks::AUDIO, desktop_tracks::MICROPHONE] {
        host.core
            .connection
            .add_track(uplink::opus_track(id, None))
            .await?;
    }
    for index in 0..desktop_tracks::VIDEO.len() {
        let track =
            send::VideoTrack::new(index, format::Codec::H264, Arc::new(negotiated.for_track()));
        host.core.connection.add_track(Arc::new(track)).await?;
    }

    let (host_receive, mut requests) = controls();
    let (viewer_receive, mut replies) = controls();
    let (tx, mut accepted) = mpsc::unbounded_channel();
    host.core.on_channel(Box::new(move |ch| {
        if ch.label() == channel::CONTROL {
            let tx = tx.clone();
            let weak = ch.downgrade();
            ch.on_open(Box::new(move || {
                let _ = tx.send(weak.upgrade().unwrap());
                Box::pin(async {})
            }));
        }
        Box::pin(async {})
    }));
    let channels = viewer.open_channels().await?;
    let control = channels
        .iter()
        .find(|ch| ch.label() == channel::CONTROL)
        .unwrap();
    let mut host_control: Option<Channel> = None;
    let mut previous = None;
    for restart in [false, true] {
        // A fast loopback handshake can finish before ICE stops gathering.
        // Both agents must finish before a new generation can start.
        if restart {
            while viewer.connection.ice_gathering_state() != RTCIceGatheringState::Complete
                || host.core.connection.ice_gathering_state() != RTCIceGatheringState::Complete
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let mut candidates = controller.local_ice_candidates();
        let offer = viewer.offer(restart, desktop_tracks::AUDIO).await?;
        let fragment = offer
            .lines()
            .find_map(|line| line.strip_prefix("a=ice-ufrag:"))
            .context("missing controller ICE generation")?
            .to_owned();
        // Signalling can deliver a candidate before the corresponding SDP.
        let early = to_candidate_init(
            candidates
                .recv()
                .await?
                .context("no controller candidate")?,
        );
        assert!(early.candidate.contains(" 127.0.0.1 "));
        assert_eq!(early.username_fragment.as_ref(), Some(&fragment));
        host.add_candidate(early.clone()).await?;
        assert_eq!(host.remote_ice.lock().await.pending.len(), 1);
        let (answer, audio) = host
            .answer(offer, restart, network::ALL, &host_receive, || true)
            .await?;
        assert!(audio.is_some());
        assert!(
            controller
                .set_remote_answer(answer, restart, viewer_receive.clone())
                .await?
                .is_some()
        );
        let candidate = host
            .local_candidate(local.recv().await.context("no host candidate")?)
            .await
            .context("discarded current host candidate")?;
        assert!(candidate.candidate.contains(" 127.0.0.1 "));
        assert!(
            candidate
                .sdp_mid
                .as_ref()
                .is_some_and(|mid| !mid.is_empty())
        );
        controller
            .add_remote_candidate(from_candidate_init(&candidate))
            .await?;
        if let Some((old, stale)) = previous.replace((fragment.clone(), early)) {
            assert_ne!(old, fragment);
            host.add_candidate(stale).await?;
            assert!(host.remote_ice.lock().await.retired.contains(&old));
        }
        assert!(host.remote_ice.lock().await.pending.is_empty());

        if host_control.is_none() {
            let incoming = accepted.recv().await.context("host CONTROL did not open")?;
            host.core.control.set_control_stream(incoming.id(), true);
            host_control = Some(incoming);
        }
        while !controller.can_switch_ice_network() || !control.is_open() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        viewer.control.set_control_stream(control.id(), true);
        assert!(viewer.control.is_negotiated() && host.core.control.is_negotiated());

        // A fresh HELLO over the same CONTROL stream proves data delivery after restart.
        let names: &[&str] = if restart { &[feature::FILES] } else { &[] };
        let bytes = peer::hello_request(&peer::hello(names));
        let id = peer::decode_hello(&bytes)?.unwrap().request_id;
        viewer.control.send_control(control, bytes).await?;
        let request = requests.recv().await.context("no host HELLO")?;
        let mut received = publisher::receive(&request, || peer::hello(names))?;
        assert!(received.handshake_request);
        assert_eq!(received.files.unwrap().files, restart);
        host.core
            .control
            .send_control(host_control.as_ref().unwrap(), received.messages.remove(0))
            .await?;
        let reply = replies.recv().await.context("no controller HELLO answer")?;
        let response = peer::decode_hello(&reply)?.unwrap();
        assert!(response.response);
        assert_eq!(response.request_id, id);
        assert_eq!(response.hello.has(feature::FILES), restart);
        assert_eq!(controller.connection_state(), PeerState::Connected);
    }
    tokio::try_join!(viewer.close(), host.core.close())?;
    assert_eq!(host.core.connection.connection_state(), PeerState::Closed);
    assert_eq!(controller.connection_state(), PeerState::Closed);
    Ok(())
}

#[tokio::test]
async fn host_answers_early_ice_and_keeps_control_across_restart() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(30), exchange()).await?
}
