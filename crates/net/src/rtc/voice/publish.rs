//! RTC descriptions, the call/channel track order and microphone loss reports.
use super::super::uplink;
use crate::send::Transport;
use anyhow::{Context, Result};
use farwing_protocol::chat::track;
use std::sync::Arc;
use std::time::Duration;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::rtp_transceiver::rtp_sender::RTCRtpSender;
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;

/// Which tracks a connection carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// To the forwarder, sent only: cameras and shares in two sizes.
    Channel,
    /// To the other device of a call, sent and received: one size each,
    /// in sections mic, camera, screen, share sound (this order on both
    /// sides; the kind of a received track is its section's).
    Call,
}

impl Layout {
    /// The kinds of the call's sections, by MID order.
    pub const CALL_SECTIONS: [&'static str; 4] = [
        track::MIC,
        track::CAM_HI,
        track::SCREEN,
        track::SCREEN_AUDIO,
    ];

    pub fn section(self) -> RTCRtpTransceiverInit {
        RTCRtpTransceiverInit {
            direction: match self {
                Self::Channel => RTCRtpTransceiverDirection::Sendonly,
                Self::Call => RTCRtpTransceiverDirection::Sendrecv,
            },
            send_encodings: Vec::new(),
        }
    }

    pub fn pictures(self) -> &'static [&'static str] {
        match self {
            Self::Channel => &[
                track::CAM_HI,
                track::CAM_LO,
                track::SCREEN,
                track::SCREEN_720,
            ],
            Self::Call => &[track::CAM_HI, track::SCREEN],
        }
    }
}

pub fn opus_track(id: &str) -> Arc<TrackLocalStaticRTP> {
    Arc::new(TrackLocalStaticRTP::new(
        RTCRtpCodecCapability {
            mime_type: "audio/opus".into(),
            clock_rate: 48_000,
            channels: 2,
            sdp_fmtp_line: farwing_rtc_wire::OPUS_FMTP.into(),
            ..Default::default()
        },
        id.to_owned(),
        "me".to_owned(),
    ))
}

/// Candidates are gathered before a call's description goes out (relays
/// take a moment).
const GATHER_CALL: Duration = Duration::from_secs(3);
/// The forwarder needs none of ours: it answers our checks wherever they
/// come from (peer-reflexive); the host candidates come at once.
const GATHER_FORWARDER: Duration = Duration::from_millis(300);
/// The far end's receiver reports on the mic's sender steer the Opus rate.
pub fn follow_loss(sender: Arc<RTCRtpSender>, report: impl Fn(u8) + Send + 'static) {
    tokio::spawn(async move {
        while let Ok((packets, _)) = sender.read_rtcp().await {
            for packet in packets {
                if let Some(rr) = packet
                    .as_any()
                    .downcast_ref::<webrtc::rtcp::receiver_report::ReceiverReport>()
                    && let Some(block) = rr.reports.first()
                {
                    report(block.fraction_lost);
                }
            }
        }
    });
}

/// The local description once candidates are in (or after the layout deadline).
pub async fn gathered(
    pc: &RTCPeerConnection,
    description: RTCSessionDescription,
    layout: Layout,
) -> Result<String> {
    let wait = match layout {
        Layout::Call => GATHER_CALL,
        Layout::Channel => GATHER_FORWARDER,
    };
    let mut done = pc.gathering_complete_promise().await;
    pc.set_local_description(description).await?;
    let _ = tokio::time::timeout(wait, done.recv()).await;
    Ok(pc
        .local_description()
        .await
        .context("no local description")?
        .sdp)
}

pub async fn open(
    transport: &Transport,
    ice_servers: Vec<RTCIceServer>,
    aggressive_punching: bool,
    layout: Layout,
) -> Result<Arc<RTCPeerConnection>> {
    uplink::open(
        transport,
        ice_servers,
        aggressive_punching,
        layout == Layout::Call,
        // Calls use H.264 both ways to avoid browsers preferring another codec.
        |codec| {
            layout == Layout::Channel
                || codec.mime_type.eq_ignore_ascii_case("video/h264")
                || codec.mime_type == farwing_rtc_wire::RSFEC_MIME_TYPE
        },
    )
    .await
    .context("create voice uplink")
}

/// Each track's media section (after the offer): (kind, mid).
pub async fn mids(pc: &RTCPeerConnection) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for transceiver in pc.get_transceivers().await {
        let (Some(mid), Some(local)) =
            (transceiver.mid(), transceiver.sender().await.track().await)
        else {
            continue;
        };
        out.push((local.id().to_owned(), mid.to_string()));
    }
    out
}
