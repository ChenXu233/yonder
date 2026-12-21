//! Bind camera selection and the native share target to voice controls.
pub(crate) use crate::platform::voice_video::capture::Shown;
use anyhow::Result;
pub(crate) use farwing_client_core::features::voice::uplink::Quality;

pub(crate) fn camera_spec(id: Option<&str>) -> Result<crate::media::camera::Spec> {
    use crate::platform::camera;
    farwing_client_core::features::voice::uplink::camera_spec(
        &camera::list()?,
        id,
        camera::default_spec,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use farwing_client_core::features::voice::uplink::ChatUplink;
    use farwing_net::rtc::voice::publish::Layout;
    use farwing_protocol::chat::track;
    use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
    use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection as Direction;

    #[tokio::test]
    async fn voice_uplinks_create_their_own_tracks_without_a_host() -> Result<()> {
        for layout in [Layout::Channel, Layout::Call] {
            let uplink = ChatUplink::new(
                crate::features::voice::session::Windows,
                Vec::new(),
                None,
                layout,
            )
            .await?;
            let direction = match layout {
                Layout::Channel => Direction::Sendonly,
                Layout::Call => Direction::Sendrecv,
            };
            let mut tracks = Vec::new();
            for section in uplink.pc.get_transceivers().await {
                assert_eq!(section.direction(), direction);
                let local = section
                    .sender()
                    .await
                    .track()
                    .await
                    .context("missing local track")?;
                tracks.push(local.id().to_owned());
            }
            uplink.close().await;
            assert_eq!(uplink.pc.connection_state(), RTCPeerConnectionState::Closed);
            let expected: &[&str] = match layout {
                Layout::Channel => &[
                    track::MIC,
                    track::CAM_HI,
                    track::CAM_LO,
                    track::SCREEN,
                    track::SCREEN_720,
                    track::SCREEN_AUDIO,
                ],
                Layout::Call => &Layout::CALL_SECTIONS,
            };
            assert_eq!(tracks, expected);
        }
        Ok(())
    }
}
