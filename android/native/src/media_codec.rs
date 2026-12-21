//! Android MediaCodec H.264 decoder (ByteBuffer output).
use crate::video_output::{Frame, Latest, Timing};
use crate::video_receive::DecodeCommand;
use crate::yuv::{i420_to_rgba, nv12_to_rgba};
use farwing_net::video_receiver::VideoDecodeResult;
use ndk::media::media_codec::{
    DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection,
};
use ndk::media::media_format::MediaFormat;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// `OMX_COLOR_FormatYUV420Planar`: I420.
const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
/// `OMX_COLOR_FormatYUV420SemiPlanar` and its vendor aliases: NV12.
const COLOR_FORMAT_YUV420_SEMI_PLANAR: [i32; 4] = [21, 0x7FA3_0A08, 0x7F00_0001, 0x7F42_0888];
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;

/// A 4K intra frame at a high bitrate stays well inside this.
const MAX_INPUT_SIZE: i32 = crate::video_receive::MAX_ACCESS_UNIT_BYTES as i32;

pub(crate) fn spawn(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
) {
    let _ = std::thread::Builder::new()
        .name("yonder-mediacodec".to_owned())
        .spawn(move || run(commands, frames, counters, display, performance));
}

fn run(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
) {
    // Opening for a *ceiling* the stream never reaches is not free: the
    // emulator's software decoder accepts 3840x2160 at configure, reports
    // success, decodes every access unit — and never emits a frame. The
    // configured size has to be the size that will actually arrive, which is
    // the same rule the offer uses.
    let (width, height) = crate::net::decode_geometry(display);
    let geometry = (width as i32, height as i32);
    let Some(codec) = MediaCodec::from_decoder_type("video/avc") else {
        log::error!("MediaCodec has no H.264 decoder");
        return;
    };
    let mut format = MediaFormat::new();
    format.set_str("mime", "video/avc");
    // The host encodes for the display this controller reported, so this is
    // the size that arrives. Declaring a larger ceiling here (4K) makes the
    // emulator's software decoder allocate for it and then decode nothing.
    format.set_i32("width", geometry.0);
    format.set_i32("height", geometry.1);
    format.set_i32("max-input-size", MAX_INPUT_SIZE);
    // Real-time priority; decoders predating API 30 ignore low-latency.
    format.set_i32("priority", 0);
    format.set_i32("low-latency", 1);
    if let Err(error) = codec.configure(&format, None, MediaCodecDirection::Decoder) {
        log::error!("MediaCodec configure failed: {error:?}");
        return;
    }
    if let Err(error) = codec.start() {
        log::error!("MediaCodec start failed: {error:?}");
        return;
    }
    log::info!(
        "MediaCodec H.264 decoder {} started ({}x{})",
        codec.name().unwrap_or_default(),
        geometry.0,
        geometry.1
    );

    let mut pts = 0_u64;
    let mut pending: Option<DecodeCommand> = None;
    let mut layout = None;
    let mut awaiting_keyframe = false;
    // Match the output PTS to its picture, not to the oldest input. Codec
    // configuration buffers need not produce an output.
    let mut queued: std::collections::VecDeque<(i64, Instant, Instant, bool)> =
        std::collections::VecDeque::new();
    loop {
        // Once decoded, pictures are independent. If the codec already has
        // a newer one, release the old buffer before paying for RGB conversion.
        let mut latest = None;
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(output)) => {
                    let info = *output.info();
                    if info.size() <= 0 || info.flags() & BUFFER_FLAG_CODEC_CONFIG != 0 {
                        let _ = codec.release_output_buffer(output, false);
                        continue;
                    }
                    let decoded = Instant::now();
                    let timing = queued
                        .iter()
                        .position(|(pts, ..)| *pts == info.presentation_time_us())
                        .and_then(|index| queued.remove(index));
                    let processing =
                        timing.map_or(Duration::ZERO, |(_, submitted, _, _)| decoded - submitted);
                    counters.decoded(processing);
                    let geometry =
                        *layout.get_or_insert_with(|| output_geometry(&codec.output_format()));
                    performance.record_decoded_frame(
                        decoded,
                        geometry.0 as u32,
                        geometry.1 as u32,
                        timing.is_some_and(|(_, _, _, keyframe)| keyframe),
                        processing,
                    );
                    if let Some((older, ..)) = latest.replace((output, geometry, timing, decoded)) {
                        let _ = codec.release_output_buffer(older, false);
                        counters.dropped();
                    }
                }
                Ok(DequeuedOutputBufferInfoResult::OutputFormatChanged) => {
                    let geometry = output_geometry(&codec.output_format());
                    log::info!(
                        "MediaCodec output (width, height, stride, slice, color): {geometry:?}"
                    );
                    if geometry.4 != COLOR_FORMAT_YUV420_PLANAR
                        && !COLOR_FORMAT_YUV420_SEMI_PLANAR.contains(&geometry.4)
                    {
                        log::warn!(
                            "unexpected MediaCodec color format {}; reading NV12",
                            geometry.4
                        );
                    }
                    layout = Some(geometry);
                }
                Ok(DequeuedOutputBufferInfoResult::OutputBuffersChanged) => {}
                Ok(DequeuedOutputBufferInfoResult::TryAgainLater) => break,
                Err(error) => {
                    log::warn!("MediaCodec output failed: {error:?}");
                    return;
                }
            }
        }
        if let Some((output, (width, height, stride, slice, color), timing, decoded)) = latest {
            let info = output.info();
            let offset = info.offset().max(0) as usize;
            let end = offset + info.size() as usize;
            if width > 0
                && height > 0
                && width <= stride
                && height <= slice
                && let Some(data) = output.buffer().get(offset..end)
            {
                let image = if color == COLOR_FORMAT_YUV420_PLANAR {
                    i420_to_rgba(data, width, height, stride, slice)
                } else {
                    nv12_to_rgba(data, width, height, stride, slice)
                };
                let timing = timing.map(|(_, submitted, assembled, _)| Timing {
                    assembled,
                    submitted,
                    decoded,
                    converted: Instant::now(),
                });
                if frames.publish(Frame { image, timing }) {
                    counters.dropped();
                }
            } else {
                counters.dropped();
            }
            let _ = codec.release_output_buffer(output, false);
        }

        let command = if let Some(command) = pending.take() {
            command
        } else {
            match commands.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(TryRecvError::Disconnected) => break,
            }
        };
        // After a dropped frame the decoder cannot use anything but a fresh
        // IDR, so the access units in between are dropped rather than fed to a
        // decoder with a broken reference chain.
        let (data, flags) = match &command {
            DecodeCommand::Seed(data) => (data.as_slice(), BUFFER_FLAG_CODEC_CONFIG),
            DecodeCommand::Picture(frame) => {
                if awaiting_keyframe && !frame.keyframe {
                    counters.dropped();
                    frame.completion.complete(VideoDecodeResult::InvalidInput);
                    continue;
                }
                (
                    frame.data.as_ref(),
                    if frame.keyframe {
                        BUFFER_FLAG_KEY_FRAME
                    } else {
                        0
                    },
                )
            }
        };
        match codec.dequeue_input_buffer(Duration::ZERO) {
            Ok(DequeuedInputBufferResult::Buffer(mut input)) => {
                let destination = input.buffer_mut();
                if destination.len() < data.len() {
                    // The stream outgrew the decoder's configured ceiling.
                    // Skipping this access unit would leave the decoder
                    // waiting on a reference it never got, so report it and
                    // let the next keyframe re-enter.
                    log::warn!(
                        "MediaCodec input buffer too small: {} < {} bytes; waiting for the next keyframe",
                        destination.len(),
                        data.len()
                    );
                    counters.dropped();
                    awaiting_keyframe = true;
                    if let DecodeCommand::Picture(frame) = command {
                        frame.completion.complete(VideoDecodeResult::Error);
                    }
                    // There is no API to release a dequeued input buffer.
                    // Return it empty rather than exhausting the input pool.
                    if codec.queue_input_buffer(input, 0, 0, pts, 0).is_err() {
                        return;
                    }
                    pts += 33_333;
                    continue;
                }
                for (slot, byte) in destination.iter_mut().zip(data) {
                    slot.write(*byte);
                }
                if let Err(error) = codec.queue_input_buffer(input, 0, data.len(), pts, flags) {
                    log::warn!("MediaCodec queue failed: {error:?}");
                    return;
                }
                if let DecodeCommand::Picture(frame) = command {
                    // Successful queue admission is the asynchronous decoder’s result.
                    frame.completion.complete(VideoDecodeResult::Decoded);
                    if frame.keyframe {
                        awaiting_keyframe = false;
                    }
                    queued.push_back((
                        pts as i64,
                        Instant::now(),
                        frame.assembled_at,
                        frame.keyframe,
                    ));
                    if queued.len() > 32 {
                        queued.pop_front();
                    }
                }
                pts += 33_333;
            }
            Ok(DequeuedInputBufferResult::TryAgainLater) => {
                pending = Some(command);
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => {
                log::warn!("MediaCodec input failed: {error:?}");
                return;
            }
        }
    }
}

/// The output format's geometry. `MediaFormat` reports the coded size, which
/// is macroblock-aligned; `crop-*` carries the real picture inside it.
fn output_geometry(format: &MediaFormat) -> (usize, usize, usize, usize, i32) {
    let width = format
        .i32("crop-width")
        .or_else(|| format.i32("width"))
        .unwrap_or(0)
        .max(0) as usize;
    let height = format
        .i32("crop-height")
        .or_else(|| format.i32("height"))
        .unwrap_or(0)
        .max(0) as usize;
    let stride = format
        .i32("stride")
        .filter(|v| *v > 0)
        .map_or(width, |v| v as usize);
    let slice = format
        .i32("slice-height")
        .filter(|v| *v > 0)
        .map_or(height, |v| v as usize);
    let color = format.i32("color-format").unwrap_or(0);
    (width, height, stride, slice, color)
}
