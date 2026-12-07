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
    format.set_i32("width", 640);
    format.set_i32("height", 360);
    if let Err(error) = codec.configure(&format, None, MediaCodecDirection::Decoder) {
        log::error!("MediaCodec configure failed: {error:?}");
        return;
    }
    if let Err(error) = codec.start() {
        log::error!("MediaCodec start failed: {error:?}");
        return;
    }
    log::info!("MediaCodec H.264 decoder started");

    let mut pts = 0_u64;
    let mut pending: Option<DecodeCommand> = None;
    let mut color_logged = false;
    loop {
        // Drain every decoded frame before feeding more input.
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(output)) => {
                    let info = *output.info();
                    let out_format = codec.output_format();
                    let width = out_format.i32("width").unwrap_or(0) as usize;
                    let height = out_format.i32("height").unwrap_or(0) as usize;
                    let stride = out_format.i32("stride").unwrap_or(width as i32) as usize;
                    let slice = out_format.i32("slice-height").unwrap_or(height as i32) as usize;
                    let color = out_format.i32("color-format").unwrap_or(0);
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
                    log::info!("MediaCodec output format: {out_format:?}");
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
        let (data, flags) = match command {
            DecodeCommand::Seed(seed) => (seed, BUFFER_FLAG_CODEC_CONFIG),
            DecodeCommand::AccessUnit(au) => (au, 0),
        };
        match codec.dequeue_input_buffer(Duration::ZERO) {
            Ok(DequeuedInputBufferResult::Buffer(mut input)) => {
                let destination = input.buffer_mut();
                if destination.len() < data.len() {
                    log::warn!(
                        "MediaCodec input buffer too small: {} < {}",
                        destination.len(),
                        data.len()
                    );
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
