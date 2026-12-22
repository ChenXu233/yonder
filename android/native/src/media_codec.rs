//! Android MediaCodec video decoder (ByteBuffer output): H.264, H.265 and AV1,
//! including HEVC 10-bit P010 output.
use crate::color_convert::{self, ColorInfo};
use crate::video_output::{EpochGuard, Frame, Latest, Timing};
use crate::video_receive::DecodeCommand;
use farwing_client_core::media::VideoCodec;
use farwing_net::video_receiver::VideoDecodeResult;
use ndk::media::media_codec::{
    DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection,
};
use ndk::media::media_format::MediaFormat;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// `OMX_COLOR_FormatYUV420Planar`: I420.
const COLOR_FORMAT_YUV420_PLANAR: i32 = 19;
/// `OMX_COLOR_FormatYUV420SemiPlanar` and its vendor aliases: NV12.
const COLOR_FORMAT_YUV420_SEMI_PLANAR: [i32; 4] = [21, 0x7FA3_0A08, 0x7F00_0001, 0x7F42_0888];
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;

/// A 4K intra frame at a high bitrate stays well inside this.
const MAX_INPUT_SIZE: i32 = crate::video_receive::MAX_ACCESS_UNIT_BYTES as i32;

#[derive(Clone, Default)]
pub(crate) struct MediaCodecOptions {
    pub bit10: bool,
    pub epoch: Option<(Arc<EpochGuard>, u64)>,
    pub present_cb: Option<Arc<dyn Fn(Instant) + Send + Sync>>,
}

#[allow(dead_code)]
pub(crate) fn spawn(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    codec: VideoCodec,
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
) {
    spawn_with_options(
        commands,
        frames,
        counters,
        display,
        codec,
        performance,
        MediaCodecOptions::default(),
    );
}

pub(crate) fn spawn_with_options(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    codec: VideoCodec,
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
    options: MediaCodecOptions,
) {
    let _ = std::thread::Builder::new()
        .name("yonder-mediacodec".to_owned())
        .spawn(move || {
            run(
                commands,
                frames,
                counters,
                display,
                codec,
                performance,
                options,
            )
        });
}

fn mime(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "video/avc",
        VideoCodec::H265 => "video/hevc",
        VideoCodec::Av1 => "video/av01",
    }
}

/// `MediaCodecInfo.CodecCapabilities.COLOR_FormatYUVP010`, read via JNI so no
/// numeric constant is guessed. Cached once per process.
fn color_format_yuv_p010() -> Option<i32> {
    static VALUE: OnceLock<Option<i32>> = OnceLock::new();
    *VALUE.get_or_init(|| {
        let native = crate::intent::installed();
        if native.vm.is_null() {
            return None;
        }
        let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast::<jni::sys::JavaVM>()) };
        vm.attach_current_thread(|env| -> jni::errors::Result<i32> {
            env.get_static_field(
                jni::jni_str!("android/media/MediaCodecInfo$CodecCapabilities"),
                jni::jni_str!("COLOR_FormatYUVP010"),
                jni::jni_sig!("I"),
            )?
            .i()
        })
        .ok()
    })
}

/// Configure and start a MediaCodec decoder. Each attempt uses a fresh
/// instance so a rejected `profile` hint can be retried cleanly.
fn open_decoder(
    mime: &str,
    codec: VideoCodec,
    width: u32,
    height: u32,
    bit10: bool,
) -> Option<MediaCodec> {
    let mut candidates: Vec<(Option<String>, bool)> = Vec::new();
    if bit10 && codec == VideoCodec::H265 {
        if let Some(name) = crate::capabilities::hevc_main10_codec_name(width, height) {
            candidates.push((Some(name), true));
        }
        candidates.push((None, true));
        candidates.push((None, false));
    } else {
        candidates.push((None, false));
    }

    for (name_opt, use_main10_profile) in candidates {
        let decoder = match &name_opt {
            Some(name) => MediaCodec::from_codec_name(name),
            None => MediaCodec::from_decoder_type(mime),
        };
        let Some(decoder) = decoder else {
            continue;
        };
        let mut format = MediaFormat::new();
        format.set_str("mime", mime);
        format.set_i32("width", width as i32);
        format.set_i32("height", height as i32);
        format.set_i32("max-input-size", MAX_INPUT_SIZE);
        format.set_i32("priority", 0);
        format.set_i32("low-latency", 1);
        if use_main10_profile {
            if let Some(profile) = crate::capabilities::hevc_main10_profile() {
                format.set_i32("profile", profile);
            }
        }
        if let Err(error) = decoder.configure(&format, None, MediaCodecDirection::Decoder) {
            log::warn!(
                "MediaCodec configure failed (name={name_opt:?}, main10_profile={use_main10_profile}): {error:?}"
            );
            continue;
        }
        if let Err(error) = decoder.start() {
            log::warn!("MediaCodec start failed: {error:?}");
            let _ = decoder.stop();
            continue;
        }
        return Some(decoder);
    }
    None
}

struct QueuedInput {
    pts: i64,
    submitted: Instant,
    assembled: Instant,
    received_at: Instant,
    keyframe: bool,
    color: ColorInfo,
    explicit_color: bool,
}

#[derive(Clone, Copy, Debug)]
struct OutputGeometry {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: i32,
    standard: Option<i32>,
    transfer: Option<i32>,
    range: Option<i32>,
}

fn run(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    codec: VideoCodec,
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
    options: MediaCodecOptions,
) {
    let (width, height) = crate::net::decode_geometry(display);
    let mime = mime(codec);
    let Some(decoder) = open_decoder(mime, codec, width, height, options.bit10) else {
        log::error!(
            "MediaCodec has no usable decoder for {mime} (bit10={})",
            options.bit10
        );
        while let Ok(command) = commands.try_recv() {
            if let DecodeCommand::Picture(frame) = command {
                frame.completion.complete(VideoDecodeResult::InvalidInput);
            }
        }
        return;
    };
    log::info!(
        "MediaCodec {mime} decoder {} started ({}x{}, bit10={})",
        decoder.name().unwrap_or_default(),
        width,
        height,
        options.bit10
    );

    let mut pts = 0_u64;
    let mut pending_queue: VecDeque<DecodeCommand> = VecDeque::new();
    let mut layout: Option<OutputGeometry> = None;
    let mut awaiting_keyframe = false;
    let mut queued: VecDeque<QueuedInput> = VecDeque::new();
    let mut latest: Option<(
        ndk::media::media_codec::OutputBuffer<'_>,
        OutputGeometry,
        Option<QueuedInput>,
        Instant,
    )> = None;

    'outer: loop {
        // Drain every decoded output currently available, releasing superseded
        // pictures before paying for RGB conversion.
        loop {
            match decoder.dequeue_output_buffer(Duration::ZERO) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(output)) => {
                    let info = *output.info();
                    if info.size() <= 0 || info.flags() & BUFFER_FLAG_CODEC_CONFIG != 0 {
                        let _ = decoder.release_output_buffer(output, false);
                        continue;
                    }
                    let decoded = Instant::now();
                    let found = queued
                        .iter()
                        .position(|q| q.pts == info.presentation_time_us())
                        .and_then(|index| queued.remove(index));
                    let processing = found.as_ref().map_or(Duration::ZERO, |q| {
                        decoded.saturating_duration_since(q.submitted)
                    });
                    let keyframe = found.as_ref().is_some_and(|q| q.keyframe);
                    let geometry = match layout {
                        Some(g) if g.color != 0 || g.width > 0 => g,
                        _ => {
                            let g = output_geometry(&decoder.output_format());
                            layout = Some(g);
                            g
                        }
                    };
                    counters.decoded(processing);
                    performance.record_decoded_frame(
                        decoded,
                        geometry.width as u32,
                        geometry.height as u32,
                        keyframe,
                        processing,
                    );
                    if let Some((older, ..)) = latest.replace((output, geometry, found, decoded)) {
                        let _ = decoder.release_output_buffer(older, false);
                        counters.dropped();
                    }
                }
                Ok(DequeuedOutputBufferInfoResult::OutputFormatChanged) => {
                    let geometry = output_geometry(&decoder.output_format());
                    log::info!("MediaCodec output geometry/color: {geometry:?}");
                    layout = Some(geometry);
                }
                Ok(DequeuedOutputBufferInfoResult::OutputBuffersChanged) => {}
                Ok(DequeuedOutputBufferInfoResult::TryAgainLater) => break,
                Err(error) => {
                    log::warn!("MediaCodec output failed: {error:?}");
                    break 'outer;
                }
            }
        }

        if let Some((output, geometry, timing_info, decoded)) = latest.take() {
            let info = output.info();
            let offset = info.offset().max(0) as usize;
            let full = output.buffer().get(offset..);
            let color = match &timing_info {
                Some(q) if q.explicit_color => q.color,
                _ => ColorInfo::from_media_format(
                    geometry.standard,
                    geometry.transfer,
                    geometry.range,
                ),
            };
            let is_i420 = geometry.color == COLOR_FORMAT_YUV420_PLANAR;
            let is_nv12 = COLOR_FORMAT_YUV420_SEMI_PLANAR.contains(&geometry.color);
            let is_p010_fmt = color_format_yuv_p010().is_some_and(|v| v == geometry.color);
            // When bit10 decoding is requested, a non-NV12/non-I420 format is P010.
            let treat_as_p010 = is_p010_fmt || (!is_i420 && !is_nv12 && options.bit10);

            let image = match full {
                Some(buf) if geometry.width > 0 && geometry.height > 0 => {
                    if is_i420 {
                        Some(color_convert::i420_to_rgba_cropped(
                            buf,
                            geometry.left,
                            geometry.top,
                            geometry.width,
                            geometry.height,
                            geometry.stride,
                            geometry.slice,
                            color,
                        ))
                    } else if treat_as_p010 {
                        match color_convert::p010_layout(
                            buf.len(),
                            geometry.width,
                            geometry.height,
                            geometry.stride,
                            geometry.slice,
                        ) {
                            Some(p010) => Some(color_convert::p010_to_rgba_cropped(
                                buf,
                                p010,
                                geometry.left,
                                geometry.top,
                                geometry.width,
                                geometry.height,
                                color,
                            )),
                            None => {
                                log::warn!(
                                    "P010 layout rejected (len={} w={} h={} stride={} slice={} color={}); dropping and releasing buffer",
                                    buf.len(),
                                    geometry.width,
                                    geometry.height,
                                    geometry.stride,
                                    geometry.slice,
                                    geometry.color,
                                );
                                None
                            }
                        }
                    } else {
                        Some(color_convert::nv12_to_rgba_cropped(
                            buf,
                            geometry.left,
                            geometry.top,
                            geometry.width,
                            geometry.height,
                            geometry.stride,
                            geometry.slice,
                            color,
                        ))
                    }
                }
                _ => None,
            };

            if let Some(image) = image {
                let timing = timing_info.as_ref().map(|q| Timing {
                    assembled: q.assembled,
                    submitted: q.submitted,
                    decoded,
                    converted: Instant::now(),
                });
                let received_at = timing_info.as_ref().map(|q| q.received_at);
                let frame = Frame { image, timing };
                let published = match &options.epoch {
                    Some((guard, epoch)) => guard.publish(*epoch, &frames, frame),
                    None => Some(frames.publish(frame)),
                };
                if let Some(replaced) = published {
                    if replaced {
                        performance.record_dropped_present_frame();
                        counters.dropped();
                    }
                    if let (Some(cb), Some(at)) = (&options.present_cb, received_at) {
                        cb(at);
                    }
                }
            } else {
                counters.dropped();
            }
            // Always release the codec output buffer back to the pool.
            let _ = decoder.release_output_buffer(output, false);
        }

        // Poll command channel every iteration (even while retrying a pending
        // input) so disconnect exits promptly.
        for _ in 0..4 {
            match commands.try_recv() {
                Ok(command) => pending_queue.push_back(command),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'outer,
            }
        }
        let Some(command) = pending_queue.pop_front() else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };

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

        match decoder.dequeue_input_buffer(Duration::ZERO) {
            Ok(DequeuedInputBufferResult::Buffer(mut input)) => {
                let destination = input.buffer_mut();
                if destination.len() < data.len() {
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
                    if decoder.queue_input_buffer(input, 0, 0, pts, 0).is_err() {
                        break 'outer;
                    }
                    pts += 33_333;
                    continue;
                }
                for (slot, byte) in destination.iter_mut().zip(data) {
                    slot.write(*byte);
                }
                if let Err(error) = decoder.queue_input_buffer(input, 0, data.len(), pts, flags) {
                    log::warn!("MediaCodec queue failed: {error:?}");
                    if let DecodeCommand::Picture(frame) = command {
                        frame.completion.complete(VideoDecodeResult::Error);
                    }
                    break 'outer;
                }
                if let DecodeCommand::Picture(frame) = command {
                    // Successful queue admission is the asynchronous decoder's result.
                    frame.completion.complete(VideoDecodeResult::Decoded);
                    if frame.keyframe {
                        awaiting_keyframe = false;
                    }
                    queued.push_back(QueuedInput {
                        pts: pts as i64,
                        submitted: Instant::now(),
                        assembled: frame.assembled_at,
                        received_at: frame.received_at,
                        keyframe: frame.keyframe,
                        color: ColorInfo::from_color_space(frame.color_space),
                        explicit_color: frame.color_space.is_some(),
                    });
                    if queued.len() > 64 {
                        queued.pop_front();
                    }
                }
                pts += 33_333;
            }
            Ok(DequeuedInputBufferResult::TryAgainLater) => {
                pending_queue.push_front(command);
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => {
                log::warn!("MediaCodec input failed: {error:?}");
                if let DecodeCommand::Picture(frame) = command {
                    frame.completion.complete(VideoDecodeResult::Error);
                }
                break 'outer;
            }
        }
    }

    // Clean shutdown: release held output buffer, complete queued pictures, stop codec.
    if let Some((older, ..)) = latest.take() {
        let _ = decoder.release_output_buffer(older, false);
    }
    for command in pending_queue {
        if let DecodeCommand::Picture(frame) = command {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
        }
    }
    while let Ok(command) = commands.try_recv() {
        if let DecodeCommand::Picture(frame) = command {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
        }
    }
    if let Err(error) = decoder.stop() {
        log::debug!("MediaCodec stop on exit: {error:?}");
    }
    drop(decoder);
}

/// The output format's geometry and color keys. `MediaFormat` reports the coded
/// size, which is macroblock-aligned; `crop-*` carries the real picture inside it.
fn output_geometry(format: &MediaFormat) -> OutputGeometry {
    let raw_width = format.i32("width").unwrap_or(0).max(0) as usize;
    let raw_height = format.i32("height").unwrap_or(0).max(0) as usize;
    let left = format
        .i32("crop-left")
        .filter(|v| *v >= 0)
        .map_or(0, |v| v as usize);
    let top = format
        .i32("crop-top")
        .filter(|v| *v >= 0)
        .map_or(0, |v| v as usize);
    let width = if let Some(w) = format.i32("crop-width").filter(|v| *v > 0) {
        w as usize
    } else if let Some(right) = format.i32("crop-right").filter(|v| *v >= 0) {
        raw_width.saturating_sub(left + right as usize)
    } else {
        raw_width.saturating_sub(left)
    };
    let height = if let Some(h) = format.i32("crop-height").filter(|v| *v > 0) {
        h as usize
    } else if let Some(bottom) = format.i32("crop-bottom").filter(|v| *v >= 0) {
        raw_height.saturating_sub(top + bottom as usize)
    } else {
        raw_height.saturating_sub(top)
    };
    let stride = format
        .i32("stride")
        .filter(|v| *v > 0)
        .map_or(width, |v| v as usize);
    let slice = format
        .i32("slice-height")
        .filter(|v| *v > 0)
        .map_or(height, |v| v as usize);
    OutputGeometry {
        left,
        top,
        width,
        height,
        stride,
        slice,
        color: format.i32("color-format").unwrap_or(0),
        standard: format.i32("color-standard"),
        transfer: format.i32("color-transfer"),
        range: format.i32("color-range"),
    }
}

/// H.265 and AV1 decoders the phone's MediaCodec reports for this picture size.
/// Kept for `net/rtc.rs` until main agent switches to `capabilities::media_decoders`.
#[allow(dead_code)]
pub(crate) fn extra_decoders(width: u32, height: u32) -> Vec<farwing_protocol::session::Decoder> {
    crate::capabilities::media_decoders(width, height, false, false)
        .into_iter()
        .filter(|d| d.codec != farwing_protocol::session::Codec::H264)
        .collect()
}
