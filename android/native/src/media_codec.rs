//! Android MediaCodec H.264 decoder (ByteBuffer output).
use crate::net::{DecodeCommand, VideoFrame};
use crate::yuv::{i420_to_rgba, nv12_to_rgba};
use ndk::media::media_codec::{
    DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection,
};
use ndk::media::media_format::MediaFormat;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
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
    frames: SyncSender<VideoFrame>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
) {
    let _ = std::thread::Builder::new()
        .name("farwing-mediacodec".to_owned())
        .spawn(move || run(commands, frames, counters, display));
}

fn run(
    commands: Receiver<DecodeCommand>,
    frames: SyncSender<VideoFrame>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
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
    if let Err(error) = codec.configure(&format, None, MediaCodecDirection::Decoder) {
        log::error!("MediaCodec configure failed: {error:?}");
        return;
    }
    if let Err(error) = codec.start() {
        log::error!("MediaCodec start failed: {error:?}");
        return;
    }
    log::info!(
        "MediaCodec H.264 decoder started ({}x{})",
        geometry.0,
        geometry.1
    );

    let mut pts = 0_u64;
    let mut pending: Option<DecodeCommand> = None;
    let mut color_logged = false;
    let mut awaiting_keyframe = false;
    // Match the output PTS to its picture, not to the oldest input. Codec
    // configuration buffers need not produce an output.
    let mut queued: std::collections::VecDeque<(i64, Instant, Instant)> =
        std::collections::VecDeque::new();
    loop {
        // Drain every decoded frame before feeding more input.
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(output)) => {
                    let info = *output.info();
                    let out_format = codec.output_format();
                    let (width, height, stride, slice, color) = output_geometry(&out_format);
                    if !color_logged {
                        color_logged = true;
                        log::info!(
                            "MediaCodec output {width}x{height} stride={stride} slice={slice} color={color}"
                        );
                    }
                    let offset = info.offset().max(0) as usize;
                    let size = info.size().max(0) as usize;
                    let slice_data = output.buffer();
                    if size > 0
                        && info.flags() & BUFFER_FLAG_CODEC_CONFIG == 0
                        && offset + size <= slice_data.len()
                        && width > 0
                        && height > 0
                    {
                        let data = &slice_data[offset..offset + size];
                        // Every semi-planar and flexible layout a decoder
                        // reports here is NV12; planar I420 is the only other
                        // one, so an unknown code is treated as NV12 rather
                        // than dropped.
                        let rgba = if color == COLOR_FORMAT_YUV420_PLANAR {
                            i420_to_rgba(data, width, height, stride, slice)
                        } else {
                            if !COLOR_FORMAT_YUV420_SEMI_PLANAR.contains(&color) {
                                log::warn!(
                                    "unexpected MediaCodec color format {color}; reading NV12"
                                );
                            }
                            nv12_to_rgba(data, width, height, stride, slice)
                        };
                        let timing = queued
                            .iter()
                            .position(|(pts, ..)| *pts == info.presentation_time_us())
                            .and_then(|index| queued.remove(index));
                        counters.decoded(
                            timing.map_or(Duration::ZERO, |(_, submitted, _)| submitted.elapsed()),
                        );
                        let arrived = timing.map(|(_, _, arrived)| arrived);
                        if frames
                            .try_send(VideoFrame {
                                width,
                                height,
                                rgba,
                                arrived,
                            })
                            .is_err()
                        {
                            // The UI could not take this frame; count it as
                            // dropped instead of pretending it was shown.
                            counters.dropped();
                        }
                    }
                    let _ = codec.release_output_buffer(output, false);
                }
                Ok(DequeuedOutputBufferInfoResult::OutputFormatChanged) => {
                    let out_format = codec.output_format();
                    let geometry = output_geometry(&out_format);
                    log::info!("MediaCodec output format: {out_format:?}");
                    log::info!("MediaCodec decodes {}x{}", geometry.0, geometry.1);
                }
                Ok(DequeuedOutputBufferInfoResult::OutputBuffersChanged) => {}
                Ok(DequeuedOutputBufferInfoResult::TryAgainLater) => break,
                Err(error) => {
                    log::warn!("MediaCodec output failed: {error:?}");
                    return;
                }
            }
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
        let (data, flags, picture) = match command {
            DecodeCommand::Seed(seed) => (seed, BUFFER_FLAG_CODEC_CONFIG, None),
            DecodeCommand::AccessUnit {
                data,
                keyframe,
                arrived,
            } => {
                if awaiting_keyframe && !keyframe {
                    counters.dropped();
                    continue;
                }
                (
                    data,
                    if keyframe { BUFFER_FLAG_KEY_FRAME } else { 0 },
                    Some((keyframe, arrived)),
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
                    // There is no API to release a dequeued input buffer.
                    // Return it empty rather than exhausting the input pool.
                    if codec.queue_input_buffer(input, 0, 0, pts, 0).is_err() {
                        return;
                    }
                    pts += 33_333;
                    continue;
                }
                for (slot, byte) in destination.iter_mut().zip(&data) {
                    slot.write(*byte);
                }
                if let Err(error) = codec.queue_input_buffer(input, 0, data.len(), pts, flags) {
                    log::warn!("MediaCodec queue failed: {error:?}");
                    return;
                }
                if let Some((keyframe, arrived)) = picture {
                    if keyframe {
                        awaiting_keyframe = false;
                    }
                    queued.push_back((pts as i64, Instant::now(), arrived));
                    if queued.len() > 32 {
                        queued.pop_front();
                    }
                }
                pts += 33_333;
            }
            Ok(DequeuedInputBufferResult::TryAgainLater) => {
                pending = Some(match picture {
                    Some((keyframe, arrived)) => DecodeCommand::AccessUnit {
                        data,
                        keyframe,
                        arrived,
                    },
                    None => DecodeCommand::Seed(data),
                });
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
    let stride = format.i32("stride").unwrap_or(width as i32).max(0) as usize;
    let slice = format.i32("slice-height").unwrap_or(height as i32).max(0) as usize;
    let color = format.i32("color-format").unwrap_or(0);
    (width, height, stride, slice, color)
}
