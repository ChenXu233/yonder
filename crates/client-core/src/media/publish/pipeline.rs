//! The encoder pipeline of one stream ([`super::encode_group`]): a thread
//! that captures a screen or camera, encodes it at its members' allowance
//! and hands every frame to them. Driver objects stay on this thread; it
//! ends when its last member leaves, or reports why it cannot go on.
use super::ActiveEncoding;
use super::encode_group::{End, Group, Output};
use super::encoder;
use super::format::{Backend as Implementation, Color};
use super::parameters::{self, MIN_ENCODER_RATE};
use super::recovery::Decider;
use crate::i18n::t;
use crate::media::capture;
use crate::media::encoding::{FrameTiming, QualityTarget, Rate};
use crate::media::geometry::output_size;
use anyhow::{Context as _, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod backend;
mod cadence;
mod metrics;
#[cfg(test)]
mod tests;
pub use backend::{Backend, Encoder, Frames};

/// How long one slow member among several holds the stream back.
const PATIENCE: Duration = Duration::from_millis(100);

/// How a pipeline starts: the source and the GPU scheduling of the member
/// that opened it.
#[derive(Clone)]
pub struct Start {
    pub source: capture::Source,
    pub gpu_compatibility: bool,
}

/// Run `group`'s pipeline on its own thread.
pub fn spawn<B: Backend>(group: Arc<Group>, start: Start) {
    let running = group.clone();
    let spawned = std::thread::Builder::new()
        .name("host-encode".into())
        .spawn(move || {
            let end = match run::<B>(&running, start) {
                Ok(None) => return,
                Ok(Some(end)) => end,
                Err(error) if error.is::<capture::SourceGone>() => End::SourceGone,
                Err(error) => End::Failed(format!("{error:#}")),
            };
            if !running.stopped() {
                tracing::warn!(source = %running.key().source, ?end, "encoder pipeline ended");
            }
            running.end(end);
        });
    if let Err(error) = spawned {
        group.end(End::Failed(error.to_string()));
    }
}
/// `Ok(None)`: stopped (no members left); `Ok(Some(_))`: why the members
/// must go elsewhere.
fn run<B: Backend>(group: &Group, start: Start) -> Result<Option<End>> {
    // Initialize on this thread and drop after every device user.
    let mut runtime = B::new()?;
    // Source, encoder and format stay; the rest may be retuned.
    let initial = group.key();
    let stop = group.stop_flag();
    let format = initial.format;
    let hardware = initial.backend != Implementation::Software;
    let mut described = start.source;
    let mut frames = None::<Box<Frames<B>>>;
    let mut encoder = None::<B::Encoder>;
    // `frame-meta` numbering and the long-term reference decisions.
    let mut frame_ids = crate::media::frame_meta::Counter::default();
    let mut decider = Decider::new(0);
    let mut current = None::<((u32, u32), Color)>;
    let mut encoder_info = None::<(i32, (u32, u32))>;
    let mut cadence = cadence::Cadence::default();
    let mut cached = None::<capture::Frame<B::Texture>>;
    let mut last_frame = None::<Instant>;
    let mut encode_errors = 0u32;
    let mut admission = parameters::WindowAdmission::default();
    let mut generation = 0;
    let mut transfer = None::<B::Transfer>;
    let mut frame_metadata = std::collections::BTreeMap::new();
    let mut metrics = metrics::Metrics::default();
    let mut paused_capture_at = None::<Instant>;
    // A new duplication can first report only the pointer; until its first
    // image, wait for the next present rather than the next frame time.
    let mut quick_retries = 0u8;
    // Keep the latest unsubmitted image until another replaces it or it
    // reaches the encoder, even across a busy transfer or a quiet desktop.
    let mut pending = false;
    let mut keyframe = true;
    // The pipeline's own clock; members get frames on theirs.
    let clock = Instant::now();

    while !group.stopped() {
        let iteration_started = Instant::now();
        let key = group.key();
        let tier = key.target.tier();
        // What the members can take: the weakest active one decides.
        let vote = group.aggregate();
        let wanted = vote.is_some();
        let peak = vote.map_or(0, |v| v.peak);
        let ratio = vote.map_or(0.0, |v| v.ratio);
        let fps = vote
            .map(|v| v.fps)
            .filter(|fps| *fps > 0)
            .map_or(key.fps, |fps| fps.min(key.fps))
            .max(1);
        metrics.report(fps, described.adapter(), key.adapter);
        let (source_width, source_height) = described.size();
        let budget_size =
            crate::media::geometry::fit_size(source_width, source_height, key.maximum);
        let bounds = parameters::fixed(format, key.target, budget_size, fps);
        let quality_target = QualityTarget {
            bitrate: bounds.maximum,
            fps,
        };
        if frames.is_none() {
            // Prepared while the members' connections are still being made;
            // nothing is encoded or sent before one of them takes frames.
            let opened_at = Instant::now();
            let opened = runtime.open(&described, start.gpu_compatibility)?;
            generation = opened.generation();
            frames = Some(opened);
            quick_retries = 3;
            cadence.reset();
            tracing::info!(
                elapsed_ms = opened_at.elapsed().as_millis(),
                "host capture preparation completed"
            );
            continue;
        }
        // Nobody takes frames yet: open the encoder from the first image,
        // so the first frame only has to be encoded.
        let preroll = !wanted && encoder.is_none();
        if !wanted && !preroll {
            if last_frame.is_some() || !pending {
                cached = None;
                pending = false;
            }
            last_frame = None;
            keyframe = true;
            cadence.reset();
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let capture_state = frames
            .as_mut()
            .context(t().features.peer_capture_source_missing)?;
        let waits_for_present = capture_state.waits_for_present();
        cadence.configure(fps, waits_for_present.then(|| described.fps()));
        if let Some(delay) = cadence.delay(Instant::now()) {
            std::thread::sleep(delay);
            continue;
        }
        if wanted && group.backpressure(Instant::now(), PATIENCE) {
            metrics.backpressure_waits += 1;
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        if peak < MIN_ENCODER_RATE && !preroll {
            // Keep source/cursor observations alive during a transport
            // pause, without preprocessing the desktop at the full video
            // rate. Do not advance WindowAdmission: it counts actual
            // candidate frames.
            if paused_capture_at.is_some_and(|at| at.elapsed() < Duration::from_millis(100)) {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            paused_capture_at = Some(Instant::now());
        } else {
            paused_capture_at = None;
        }
        let hdr = key.hdr && format.depth == 10 && capture_state.hdr_available();
        let capture_started = Instant::now();
        let keyframe_due = keyframe || group.keyframe_due(capture_started);
        let repeat_at =
            last_frame.map(|at| at + Duration::from_secs_f64(1.0 / f64::from(fps.min(30))));
        let cached_due = if cached.is_some() && (pending || keyframe_due) {
            Some(capture_started)
        } else if waits_for_present {
            repeat_at
        } else {
            None
        };
        let wait_ms = cadence.timeout(capture_started, cached_due);
        let captured = capture_state.next(wait_ms, tier, key.cursor, hdr, key.maximum);
        metrics.capture.record(capture_started.elapsed());
        let captured = captured?;
        group.set_cursor(capture_state.cursor());
        if generation != capture_state.generation() {
            generation = capture_state.generation();
            encoder = None;
            encoder_info = None;
            cached = None;
            pending = false;
            cadence.reset();
            current = None;
            last_frame = None;
            transfer = None;
            keyframe = true;
        }
        described = capture_state.descriptor();
        if hdr != (key.hdr && capture_state.hdr_available() && format.depth == 10) {
            // Capture recovery or source refresh changed the effective
            // format: rebuild preprocessing and encoder before this frame.
            cached = None;
            pending = false;
            last_frame = None;
            cadence.reset();
            continue;
        }
        if !capture_state.available() {
            cached = None;
            pending = false;
            last_frame = None;
            cadence.reset();
            group.set_visible(false);
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let fresh = captured.is_some();
        if let Some(frame) = captured {
            metrics.new_frames += u64::from(frame.is_new);
            cached = Some(frame);
            pending = true;
        } else {
            metrics.empty_captures += 1;
        }
        let Some(image) = cached.as_ref() else {
            if quick_retries > 0 {
                quick_retries -= 1;
                cadence.reset();
            }
            continue;
        };
        let now = Instant::now();
        if !pending && !keyframe_due && repeat_at.is_some_and(|at| now < at) {
            continue;
        }
        if !cadence.admit(now) {
            continue;
        }
        // A zero/tiny allowance is a transport pause, not an encoder
        // failure. Do not fabricate bandwidth by clamping it to a floor.
        if peak < MIN_ENCODER_RATE && !preroll {
            continue;
        }
        let (media_rate, discard_frame) = if preroll {
            (peak, false)
        } else {
            admission.next(peak, MIN_ENCODER_RATE, ratio)
        };
        if discard_frame {
            metrics.admission_drops += 1;
            continue;
        }
        let mut frame = image.clone();
        // A preroll image may predate the viewer's clock. Timestamp it on
        // first delivery, just as repeats get a fresh presentation time.
        if !fresh && (!pending || last_frame.is_none()) {
            frame.captured = now;
            frame.is_new = pending;
        }
        let size = output_size(frame.width, frame.height, tier);
        let color = if key.target == parameters::Target::Lossless {
            Color::Rgb
        } else if hdr {
            Color::Hdr
        } else {
            Color::Sdr
        };
        let source_device = capture_state.device();
        let device = match runtime.encoding_device(source_device, &described, &key) {
            Ok(device) => device,
            Err(error) => {
                tracing::warn!(%error, ?key, "encoder adapter failed");
                return Ok(Some(End::Candidate));
            }
        };
        let initial = Rate {
            target: bounds.initial.max(300_000),
            peak: bounds.initial.max(300_000),
            fps,
            tier,
            quality_target,
            smooth: key.cinema,
        };
        if current.is_some_and(|(old_size, old_color)| old_size != size || old_color != color)
            && let Some(active) = encoder.as_mut()
        {
            match active.reconfigure_stream(&device, size, format, initial, color) {
                Ok(true) => {
                    encoder_info = Some((active.implementation(), active.maximum_size()));
                    current = Some((size, color));
                    frame_metadata.clear();
                    frame_ids.restart();
                    decider.reset(active.ltr_slots());
                    encode_errors = 0;
                    keyframe = true;
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, ?size, "host encoder stream reconfiguration rejected; rebuilding")
                }
            }
        }
        if current.is_none_or(|(old_size, old_color)| old_size != size || old_color != color) {
            // Its members may have left while the source opened.
            if group.stopped() {
                break;
            }
            let rebuilding = Instant::now();
            // Release before replacement to avoid consuming a second driver
            // session solely for a size transition.
            drop(encoder.take());
            let close_ms = rebuilding.elapsed().as_secs_f64() * 1000.;
            match runtime.open_encoder(&device, &key, size, initial, color) {
                Ok(created) => {
                    tracing::info!(
                        ?size,
                        ?key,
                        close_ms,
                        elapsed_ms = rebuilding.elapsed().as_secs_f64() * 1000.,
                        "host encoder replacement completed"
                    );
                    encoder_info = Some((created.implementation(), created.maximum_size()));
                    frame_ids.restart();
                    decider.reset(created.ltr_slots());
                    encoder = Some(created);
                }
                Err(error) => {
                    tracing::warn!(%error, ?key, "host encoder initialization failed; disabling this candidate");
                    return Ok(Some(End::Candidate));
                }
            }
            current = Some((size, color));
            group.set_size(size);
            frame_metadata.clear();
            encode_errors = 0;
            keyframe = true;
        }
        if preroll {
            cadence.reset();
            tracing::debug!(?size, "host encoder prepared while connecting");
            continue;
        }
        let active_encoder = encoder
            .as_mut()
            .context(t().features.peer_encoder_missing)?;
        let needs_transfer = device != *source_device;
        let transfer_started = Instant::now();
        let prepared = if needs_transfer {
            B::transfer(&mut transfer, source_device, &device, &frame, &stop)
        } else {
            Ok(None)
        };
        if needs_transfer {
            metrics.transfer.record(transfer_started.elapsed());
        }
        if needs_transfer && prepared.as_ref().is_ok_and(|frame| frame.is_none()) {
            metrics.transfer_busy += 1;
            continue;
        }
        pending = false;
        // Any member's keyframe need (a newcomer, PLI/FIR, lost frames).
        let shared_keyframe = group.take_keyframe(Instant::now());
        let encoded = (|| -> Result<_> {
            // Delivery failures share the source-loss/candidate-recovery exits.
            let delivery = prepared?;
            let rate_started = Instant::now();
            let reconfigured = active_encoder.configure_rate(Rate {
                target: media_rate,
                peak,
                fps,
                tier,
                quality_target,
                smooth: key.cinema,
            });
            metrics.rate.record(rate_started.elapsed());
            if reconfigured? {
                keyframe = true;
            }
            let own_keyframe = std::mem::take(&mut keyframe);
            let (held, requests, rtt) = group.take_feedback();
            let plan = decider.plan(
                Instant::now(),
                own_keyframe | shared_keyframe,
                frame_ids.epoch(),
                &held,
                &requests,
                rtt.unwrap_or(Duration::from_millis(100)),
            );
            if !requests.is_empty() {
                tracing::debug!(target: "farwing::recovery", ?requests, control = ?plan.control,
                    "recovery requested");
            }
            if plan.control.keyframe && shared_keyframe && group.shared() {
                tracing::info!("shared encoder encodes a keyframe for its members");
            }
            let encode_started = Instant::now();
            let timestamp = (frame.captured.duration_since(clock).as_nanos() / 100) as i64;
            frame_metadata.insert(
                timestamp,
                (
                    frame.captured,
                    encode_started,
                    frame.is_new,
                    frame.hdr_metadata,
                ),
            );
            while frame_metadata.len() > 2048 {
                frame_metadata.pop_first();
            }
            let encoded = active_encoder.encode_with(
                delivery
                    .as_ref()
                    .map_or(&frame.texture, |d| &d.as_ref().texture),
                timestamp,
                plan.control,
                &stop,
            );
            metrics.encode.record(encode_started.elapsed());
            let encoded = encoded?;
            for output in &encoded {
                if let Some(actual) = crate::media::video_format::parse_stream_format(
                    output.format.codec.media(),
                    &output.data,
                ) {
                    anyhow::ensure!(
                        encoder::matches_output(&actual, output.format, size),
                        "{}",
                        t().features.peer_encoder_output_mismatch
                    );
                    // An aligned-only AV1 encoder pads the picture and only
                    // declares its real size: a viewer that cannot crop would
                    // show the padding and misplace the pointer.
                    if output.format.codec == crate::media::encoding::Codec::Av1
                        && (actual.coded_width, actual.coded_height) != size
                        && !group.av1_visible_size()
                    {
                        tracing::warn!(
                            coded = ?(actual.coded_width, actual.coded_height),
                            ?size,
                            "AV1 padding a viewer cannot crop; trying another encoder"
                        );
                        return Err(encoder::SwitchCandidate(
                            t().features.peer_av1_padding_unsupported.to_owned(),
                        )
                        .into());
                    }
                }
            }
            Ok((encoded, plan, Instant::now()))
        })();
        metrics.work.record(iteration_started.elapsed());
        if group.stopped() {
            break;
        }
        let (encoded, plan, encode_finished) = match encoded {
            Ok(encoded) => {
                encode_errors = 0;
                encoded
            }
            Err(error) => {
                // The members still wait for a keyframe.
                keyframe = true;
                if B::device_lost(source_device) {
                    tracing::warn!(%error, "capture graphics device was removed; recreating the source");
                    encoder = None;
                    encoder_info = None;
                    current = None;
                    cached = None;
                    frames = None;
                    transfer = None;
                    runtime.reset_device();
                    last_frame = None;
                    group.set_visible(false);
                    continue;
                }
                encode_errors += 1;
                tracing::warn!(%error, hardware, consecutive = encode_errors, "host encoding failed");
                cadence.retry_later(Instant::now());
                if encode_errors >= 10
                    || error.downcast_ref::<encoder::SwitchCandidate>().is_some()
                    || B::device_lost(&device)
                {
                    // Do not endlessly reopen an encoder after its
                    // consecutive failures: the members pick another.
                    return Ok(Some(End::Candidate));
                }
                continue;
            }
        };
        metrics.encoded_frames += encoded.len() as u64;
        if plan.control.keyframe && !encoded.iter().any(|frame| frame.keyframe) {
            keyframe = true;
        }
        last_frame = Some(now);
        if !encoded.is_empty()
            && let Some((implementation, maximum_size)) = encoder_info
        {
            let capture = capture_state.backend_name().to_owned();
            group.set_output(Output {
                implementation,
                maximum_size,
                capture,
                source: described.clone(),
                target: key.target,
                fps,
                format,
                budget_size,
                backend: key.backend,
                visible: true,
                video: ActiveEncoding {
                    preferred_gpu: None,
                    preferred_codec: None,
                    selection: Default::default(),
                    backend: key.backend,
                    adapter: key.adapter,
                    format,
                    size,
                    fps,
                    target_bps: media_rate,
                },
            });
        }
        for mut frame in encoded {
            if let Some((captured, input_started, is_new, metadata)) =
                frame_metadata.remove(&frame.timestamp_100ns)
            {
                frame.is_new = is_new;
                frame.color.hdr_metadata = if frame.color.transfer == 16 {
                    metadata
                } else {
                    None
                };
                frame.timing = Some(FrameTiming {
                    captured,
                    encode_started: input_started,
                    encode_finished,
                });
            }
            let mut meta = frame_ids.next(frame.keyframe);
            if decider.encoded(&plan, &mut meta, frame.keyframe, frame.ltr, Instant::now()) {
                tracing::warn!(target: "farwing::recovery",
                    "encoder did not code the recovery frame; sending a keyframe");
                keyframe = true;
            }
            if meta.recovery() {
                tracing::debug!(target: "farwing::recovery", frame = meta.frame_id,
                    reference = meta.ref_id, bytes = frame.data.len(), "recovery frame encoded");
            }
            frame.meta = Some(meta);
            // No B frames: older metadata cannot belong to a later output.
            while frame_metadata
                .first_key_value()
                .is_some_and(|(&timestamp, _)| timestamp < frame.timestamp_100ns)
            {
                frame_metadata.pop_first();
            }
            group.publish(&frame, clock);
        }
    }
    Ok(None)
}
