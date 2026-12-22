//! Android MediaCodec video decoder (ByteBuffer output): H.264, H.265 and AV1.
use crate::video_output::{Frame, Latest, Timing};
use crate::video_receive::DecodeCommand;
use crate::yuv::{i420_to_rgba, nv12_to_rgba};
use farwing_client_core::media::VideoCodec;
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
    codec: VideoCodec,
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
) {
    let _ = std::thread::Builder::new()
        .name("yonder-mediacodec".to_owned())
        .spawn(move || run(commands, frames, counters, display, codec, performance));
}

fn mime(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "video/avc",
        VideoCodec::H265 => "video/hevc",
        VideoCodec::Av1 => "video/av01",
    }
}

fn run(
    commands: Receiver<DecodeCommand>,
    frames: Arc<Latest>,
    counters: std::sync::Arc<crate::net::ReceiverCounters>,
    display: (u32, u32),
    codec: VideoCodec,
    performance: farwing_client_core::diagnostics::performance::PerformanceMonitor,
) {
    // Opening for a *ceiling* the stream never reaches is not free: the
    // emulator's software decoder accepts 3840x2160 at configure, reports
    // success, decodes every access unit — and never emits a frame. The
    // configured size has to be the size that will actually arrive, which is
    // the same rule the offer uses.
    let (width, height) = crate::net::decode_geometry(display);
    let geometry = (width as i32, height as i32);
    let mime = mime(codec);
    let Some(decoder) = MediaCodec::from_decoder_type(mime) else {
        log::error!("MediaCodec has no decoder for {mime}");
        return;
    };
    let mut format = MediaFormat::new();
    format.set_str("mime", mime);
    // The host encodes for the display this controller reported, so this is
    // the size that arrives. Declaring a larger ceiling here (4K) makes the
    // emulator's software decoder allocate for it and then decode nothing.
    format.set_i32("width", geometry.0);
    format.set_i32("height", geometry.1);
    format.set_i32("max-input-size", MAX_INPUT_SIZE);
    // Real-time priority; decoders predating API 30 ignore low-latency.
    format.set_i32("priority", 0);
    format.set_i32("low-latency", 1);
    if let Err(error) = decoder.configure(&format, None, MediaCodecDirection::Decoder) {
        log::error!("MediaCodec configure failed: {error:?}");
        return;
    }
    if let Err(error) = decoder.start() {
        log::error!("MediaCodec start failed: {error:?}");
        return;
    }
    log::info!(
        "MediaCodec {mime} decoder {} started ({}x{})",
        decoder.name().unwrap_or_default(),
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
            match decoder.dequeue_output_buffer(Duration::ZERO) {
                Ok(DequeuedOutputBufferInfoResult::Buffer(output)) => {
                    let info = *output.info();
                    if info.size() <= 0 || info.flags() & BUFFER_FLAG_CODEC_CONFIG != 0 {
                        let _ = decoder.release_output_buffer(output, false);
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
                        *layout.get_or_insert_with(|| output_geometry(&decoder.output_format()));
                    performance.record_decoded_frame(
                        decoded,
                        geometry.0 as u32,
                        geometry.1 as u32,
                        timing.is_some_and(|(_, _, _, keyframe)| keyframe),
                        processing,
                    );
                    if let Some((older, ..)) = latest.replace((output, geometry, timing, decoded)) {
                        let _ = decoder.release_output_buffer(older, false);
                        counters.dropped();
                    }
                }
                Ok(DequeuedOutputBufferInfoResult::OutputFormatChanged) => {
                    let geometry = output_geometry(&decoder.output_format());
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
            let _ = decoder.release_output_buffer(output, false);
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
        match decoder.dequeue_input_buffer(Duration::ZERO) {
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
                    if decoder.queue_input_buffer(input, 0, 0, pts, 0).is_err() {
                        return;
                    }
                    pts += 33_333;
                    continue;
                }
                for (slot, byte) in destination.iter_mut().zip(data) {
                    slot.write(*byte);
                }
                if let Err(error) = decoder.queue_input_buffer(input, 0, data.len(), pts, flags) {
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

/// H.265 and AV1 decoders the phone's MediaCodec reports for this picture
/// size, as the session's decoder offer. H.264 is offered by the caller:
/// every Android device decodes it, and a failed probe falls back to it.
pub(crate) fn extra_decoders(width: u32, height: u32) -> Vec<farwing_protocol::session::Decoder> {
    use farwing_protocol::session::{Codec, Decoder};
    let native = crate::intent::installed();
    if native.vm.is_null() || native.activity.is_null() {
        return Vec::new();
    }
    let vm = unsafe { jni::JavaVM::from_raw(native.vm.cast::<jni::sys::JavaVM>()) };
    let probe = vm.attach_current_thread(|env| -> jni::errors::Result<Vec<(Codec, bool)>> {
        use jni::objects::{JObjectArray, JString, JValue};
        let list_class = env.find_class(jni::jni_str!("android/media/MediaCodecList"))?;
        // MediaCodecList.REGULAR_CODECS == 0: the codecs that are actually
        // available, not the ones the system could load on demand.
        let list = env.new_object(list_class, jni::jni_sig!("(I)V"), &[JValue::Int(0)])?;
        let infos = env
            .call_method(
                &list,
                jni::jni_str!("getCodecInfos"),
                jni::jni_sig!("()[Landroid/media/MediaCodecInfo;"),
                &[] as &[JValue],
            )?
            .l()?;
        let infos = env.cast_local::<JObjectArray>(infos)?;
        let count = infos.len(env)?;
        let mut found: Vec<(Codec, bool)> = Vec::new();
        for index in 0..count {
            let info = infos.get_element(env, index)?;
            let encoder = env
                .call_method(
                    &info,
                    jni::jni_str!("isEncoder"),
                    jni::jni_sig!("()Z"),
                    &[] as &[JValue],
                )?
                .z()?;
            if encoder {
                continue;
            }
            let name = env
                .call_method(
                    &info,
                    jni::jni_str!("getName"),
                    jni::jni_sig!("()Ljava/lang/String;"),
                    &[] as &[JValue],
                )?
                .l()?;
            let name: JString = env.cast_local::<JString>(name)?;
            let name = name.try_to_string(env)?;
            let hardware = match env.call_method(
                &info,
                jni::jni_str!("isHardwareAccelerated"),
                jni::jni_sig!("()Z"),
                &[] as &[JValue],
            ) {
                Ok(value) => value.z().unwrap_or(true),
                Err(_) => {
                    // Android 9 has no isHardwareAccelerated(): the codec name
                    // says whether it is the platform's software decoder.
                    env.exception_clear();
                    !name.starts_with("OMX.google.") && !name.starts_with("c2.android.")
                }
            };
            let types = env
                .call_method(
                    &info,
                    jni::jni_str!("getSupportedTypes"),
                    jni::jni_sig!("()[Ljava/lang/String;"),
                    &[] as &[JValue],
                )?
                .l()?;
            let types = env.cast_local::<JObjectArray>(types)?;
            let type_count = types.len(env)?;
            for t in 0..type_count {
                let ty = types.get_element(env, t)?;
                let ty: JString = env.cast_local::<JString>(ty)?;
                let ty_name = ty.try_to_string(env)?;
                let codec = match ty_name.as_str() {
                    "video/hevc" => Codec::Hevc,
                    "video/av01" => Codec::Av1,
                    _ => continue,
                };
                if found.iter().any(|(c, _)| *c == codec) {
                    continue;
                }
                let caps = env
                    .call_method(
                        &info,
                        jni::jni_str!("getCapabilitiesForType"),
                        jni::jni_sig!(
                            "(Ljava/lang/String;)Landroid/media/MediaCodecInfo$CodecCapabilities;"
                        ),
                        &[JValue::Object(&ty)],
                    )?
                    .l()?;
                let video = env
                    .call_method(
                        &caps,
                        jni::jni_str!("getVideoCapabilities"),
                        jni::jni_sig!("()Landroid/media/MediaCodecInfo$VideoCapabilities;"),
                        &[] as &[JValue],
                    )?
                    .l()?;
                if video.is_null() {
                    continue;
                }
                let supported = env
                    .call_method(
                        &video,
                        jni::jni_str!("isSizeSupported"),
                        jni::jni_sig!("(II)Z"),
                        &[JValue::Int(width as i32), JValue::Int(height as i32)],
                    )?
                    .z()?;
                if supported {
                    found.push((codec, hardware));
                }
            }
        }
        Ok(found)
    });
    let found = match probe {
        Ok(found) => found,
        Err(error) => {
            log::debug!("MediaCodec decoder probe failed: {error:?}");
            return Vec::new();
        }
    };
    let mut out: Vec<Decoder> = Vec::new();
    for codec in [Codec::Hevc, Codec::Av1] {
        let Some(&(_, hardware)) = found
            .iter()
            .find(|(c, hardware)| *c == codec && *hardware)
            .or_else(|| found.iter().find(|(c, _)| *c == codec))
        else {
            continue;
        };
        out.push(Decoder {
            codec,
            chroma444: false,
            bit10: false,
            width,
            height,
            hardware,
            av1_visible_size: true,
        });
    }
    out
}
