//! Encode the captured sound of a shared screen into encrypted or clear Opus RTP.
use anyhow::Result;
use farwing_client_core::media::frame_crypto::Codec;
use farwing_client_core::media::publish::sending::Cipher;
use std::sync::Arc;
use webrtc::track::track_local::track_local_static_rtp::TrackLocalStaticRTP;
/// Samples per channel in one packet of the share's sound (20 ms).
const SOUND_FRAME: usize = 960;
const SOUND_BITRATE: u32 = 128_000;

/// Feed stereo, interleaved 48 kHz capture blocks to the returned callback.
pub fn sender(
    track: Arc<TrackLocalStaticRTP>,
    cipher: Option<Cipher>,
) -> Result<impl FnMut(&[f32]) + Send + 'static> {
    use webrtc::track::track_local::TrackLocalWriter;
    let runtime = tokio::runtime::Handle::current();
    let mut encoder = crate::encoder::create_encoder(crate::encoder::Config {
        stereo: true,
        fec: true,
        dtx: true,
        cbr: false,
        bitrate: SOUND_BITRATE,
        bitrate_limit: SOUND_BITRATE,
        packet_ms: 20,
        max_playback_rate: 48_000,
    })
    .map_err(|e| anyhow::anyhow!("share sound encoder: {e:?}"))?;
    let mut frame: Vec<f32> = Vec::with_capacity(SOUND_FRAME * 4);
    let mut out = [0u8; 1500];
    let mut sequence: u16 = rand::random();
    let mut timestamp: u32 = rand::random();
    let mut sent = false;
    Ok(move |block: &[f32]| {
        frame.extend_from_slice(block);
        if frame.len() < SOUND_FRAME * 2 {
            return;
        }
        let pcm: Vec<f32> = frame.drain(..SOUND_FRAME * 2).collect();
        let this_ts = timestamp;
        timestamp = timestamp.wrapping_add(SOUND_FRAME as u32);
        let length = match encoder.encode_float_to_slice(&pcm, &mut out) {
            Ok(n) => n,
            Err(e) => {
                tracing::debug!(error = ?e, "share sound frame not encoded");
                return;
            }
        };
        // Silence under DTX: nothing to send.
        if length <= 2 {
            return;
        }
        let payload = match &cipher {
            Some(cipher) => match cipher
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .encrypt(Codec::Opus, &out[..length])
            {
                Ok(p) => bytes::Bytes::from(p),
                Err(_) => return,
            },
            None => bytes::Bytes::copy_from_slice(&out[..length]),
        };
        let packet = webrtc::rtp::packet::Packet {
            header: webrtc::rtp::header::Header {
                version: 2,
                sequence_number: sequence,
                timestamp: this_ts,
                ..Default::default()
            },
            payload,
        };
        sequence = sequence.wrapping_add(1);
        if !sent {
            sent = true;
            tracing::info!("voice share sound: first packet");
        }
        if let Err(e) = runtime.block_on(track.write_rtp(&packet)) {
            tracing::trace!(error = %e, "share sound packet not written");
        }
    })
}
