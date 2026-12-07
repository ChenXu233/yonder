//! Android MediaCodec H.264 decoder (ByteBuffer output).
use crate::net::{DecodeCommand, VideoFrame};
use ndk::media::media_codec::{
    DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection,
};
use ndk::media::media_format::MediaFormat;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::time::Duration;

const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
const COLOR_FORMAT_YUV420_SEMI_PLANAR: i32 = 21;
const COLOR_FORMAT_YUV420_FLEXIBLE: i32 = 0x7F42_0888;
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;

/// The largest picture this decoder opens for, matching the `session.start`
/// offer. A phone that cannot take it falls back through MediaCodec's own
/// resolution reporting.
const DECODE_CEILING: (i32, i32) = (3840, 2160);
/// A 4K intra frame at a high bitrate stays well inside this.
const MAX_INPUT_SIZE: i32 = 8 << 20;

pub(crate) fn spawn(commands: Receiver<DecodeCommand>, frames: SyncSender<VideoFrame>) {
    let _ = std::thread::Builder::new()
        .name("farwing-mediacodec".to_owned())
        .spawn(move || run(commands, frames));
}

fn run(commands: Receiver<DecodeCommand>, frames: SyncSender<VideoFrame>) {
    let Some(codec) = MediaCodec::from_decoder_type("video/avc") else {
        log::error!("MediaCodec has no H.264 decoder");
        return;
    };
    let mut format = MediaFormat::new();
    format.set_str("mime", "video/avc");
    // Announced in the SDP as 3840x2160: a hardware decoder allocates for
    // what the format says, and the stream's own SPS is applied through the
    // codec-config buffer and the `csd-*` peeks below. Declaring 640x360 here
    // made every larger picture fail to configure on device.
    format.set_i32("width", DECODE_CEILING.0);
    format.set_i32("height", DECODE_CEILING.1);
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
        "MediaCodec H.264 decoder started ({}x{} ceiling)",
        DECODE_CEILING.0,
        DECODE_CEILING.1
    );

    let mut pts = 0_u64;
    let mut pending: Option<DecodeCommand> = None;
    let mut color_logged = false;
    let mut awaiting_keyframe = false;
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
                    if offset + size <= slice_data.len() && width > 0 && height > 0 {
                        let data = &slice_data[offset..offset + size];
                        let rgba = if color == COLOR_FORMAT_YUV420_PLANAR {
                            i420_to_rgba(data, width, height, stride, slice)
                        } else {
                            // Flexible and semi-planar outputs are NV12 in practice.
                            nv12_to_rgba(data, width, height, stride, slice)
                        };
                        let _ = frames.try_send(VideoFrame {
                            width,
                            height,
                            rgba,
                        });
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
        if awaiting_keyframe {
            if !matches!(&command, DecodeCommand::Seed(_)) && !is_keyframe(&command) {
                continue;
            }
            awaiting_keyframe = false;
        }
        let (data, flags) = match command {
            DecodeCommand::Seed(seed) => (seed, BUFFER_FLAG_CODEC_CONFIG),
            DecodeCommand::AccessUnit(au) => (au, keyframe_flags(&au)),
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
                    awaiting_keyframe = true;
                    continue;
                }
                for (slot, byte) in destination.iter_mut().zip(&data) {
                    slot.write(*byte);
                }
                if let Err(error) = codec.queue_input_buffer(input, 0, data.len(), pts, flags) {
                    log::warn!("MediaCodec queue failed: {error:?}");
                    return;
                }
                pts += 33_333;
            }
            Ok(DequeuedInputBufferResult::TryAgainLater) => {
                pending = Some(if flags == BUFFER_FLAG_CODEC_CONFIG {
                    DecodeCommand::Seed(data)
                } else {
                    DecodeCommand::AccessUnit(data)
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

/// Whether an access unit carries an IDR slice (type 5).
fn is_keyframe(command: &DecodeCommand) -> bool {
    let DecodeCommand::AccessUnit(au) = command else {
        return false;
    };
    nal_types(au).iter().any(|kind| *kind == 5)
}

/// `BUFFER_FLAG_KEY_FRAME` for an IDR, so the decoder starts a fresh sequence
/// instead of predicting from pictures dropped before it.
fn keyframe_flags(au: &[u8]) -> u32 {
    if nal_types(au).iter().any(|kind| *kind == 5) {
        BUFFER_FLAG_KEY_FRAME
    } else {
        0
    }
}

fn nal_types(au: &[u8]) -> Vec<u8> {
    let mut types = Vec::new();
    let mut at = 0;
    while at + 4 <= au.len() {
        if au[at..at + 4] == [0, 0, 0, 1] && at + 5 <= au.len() {
            types.push(au[at + 4] & 0x1f);
            at += 5;
        } else {
            at += 1;
        }
    }
    types
}

fn nv12_to_rgba(data: &[u8], width: usize, height: usize, stride: usize, slice: usize) -> Vec<u8> {
    let y_size = stride * slice;
    let mut out = vec![0_u8; width * height * 4];
    if data.len() < y_size + y_size / 2 {
        return out;
    }
    for row in 0..height {
        for col in 0..width {
            let y = i32::from(data[row * stride + col]) - 16;
            let uv = y_size + (row / 2) * stride + (col / 2) * 2;
            let u = i32::from(data[uv]) - 128;
            let v = i32::from(data[uv + 1]) - 128;
            let at = (row * width + col) * 4;
            out[at] = ((298 * y + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            out[at + 1] = ((298 * y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            out[at + 2] = ((298 * y + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            out[at + 3] = 255;
        }
    }
    out
}

fn i420_to_rgba(data: &[u8], width: usize, height: usize, stride: usize, slice: usize) -> Vec<u8> {
    let y_size = stride * slice;
    let chroma_stride = stride / 2;
    let chroma_height = slice / 2;
    let u_size = chroma_stride * chroma_height;
    let mut out = vec![0_u8; width * height * 4];
    if data.len() < y_size + u_size * 2 {
        return out;
    }
    for row in 0..height {
        for col in 0..width {
            let y = i32::from(data[row * stride + col]) - 16;
            let u = i32::from(data[y_size + (row / 2) * chroma_stride + col / 2]) - 128;
            let v = i32::from(data[y_size + u_size + (row / 2) * chroma_stride + col / 2]) - 128;
            let at = (row * width + col) * 4;
            out[at] = ((298 * y + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            out[at + 1] = ((298 * y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            out[at + 2] = ((298 * y + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            out[at + 3] = 255;
        }
    }
    out
}
