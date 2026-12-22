//! Pure-Rust H.264 software decoder worker (4:2:0 and 4:4:4, 8-bit).

use crate::color_convert::{self, ColorInfo};
use crate::video_output::{EpochGuard, Frame, Latest, Timing};
use crate::video_receive::DecodeCommand;
use farwing_client_core::diagnostics::performance::PerformanceMonitor;
use farwing_h264::picture::{Chroma, Picture, Plane};
use farwing_net::video_receiver::VideoDecodeResult;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

pub(crate) struct Options {
    pub counters: Arc<crate::net::ReceiverCounters>,
    /// Per-track monitor for decoded frames and present-stage drops.
    pub performance: PerformanceMonitor,
    /// When set, only publish while this guard's epoch matches the worker epoch.
    pub epoch: Option<(Arc<EpochGuard>, u64)>,
    /// Called with the source frame's `received_at` when a picture is published.
    pub present_cb: Option<Arc<dyn Fn(Instant) + Send + Sync>>,
}

pub(crate) fn spawn(commands: Receiver<DecodeCommand>, frames: Arc<Latest>, options: Options) {
    if let Err(error) = std::thread::Builder::new()
        .name("yonder-h264-sw".to_owned())
        .spawn(move || run(commands, frames, options))
    {
        log::error!("failed to spawn H.264 software decoder thread: {error}");
    }
}

fn drain_as_invalid(commands: &Receiver<DecodeCommand>) {
    while let Ok(command) = commands.try_recv() {
        if let DecodeCommand::Picture(frame) = command {
            frame.completion.complete(VideoDecodeResult::InvalidInput);
        }
    }
}

fn run(commands: Receiver<DecodeCommand>, frames: Arc<Latest>, options: Options) {
    let mut decoder = farwing_h264::stream::Decoder::new();
    let mut waiting_for_idr = true;
    let mut scratch: Vec<u8> = Vec::new();
    while let Ok(command) = commands.recv() {
        match command {
            DecodeCommand::Seed(data) => {
                if let Err(error) = decoder.seed(&data) {
                    log::debug!("H.264 software seed rejected: {error:?}");
                }
            }
            DecodeCommand::Picture(frame) => {
                if waiting_for_idr && !frame.keyframe {
                    frame.completion.complete(VideoDecodeResult::InvalidInput);
                    options.counters.dropped();
                    continue;
                }
                let keyframe = frame.keyframe;
                let assembled = frame.assembled_at;
                let received_at = frame.received_at;
                let color = ColorInfo::from_color_space(frame.color_space);
                let started = Instant::now();
                match decoder.submit(&frame.data, 0) {
                    Ok(outputs) => {
                        frame.completion.complete(VideoDecodeResult::Decoded);
                        waiting_for_idr = false;
                        let decoded = Instant::now();
                        for output in outputs {
                            let picture = &output.picture;
                            let w = picture.crop.width;
                            let h = picture.crop.height;
                            if w == 0 || h == 0 {
                                options.counters.dropped();
                                continue;
                            }
                            let image = picture_to_rgba_into(picture, color, &mut scratch);
                            let converted = Instant::now();
                            let processing = decoded.saturating_duration_since(started);
                            let timing = Timing {
                                assembled,
                                submitted: started,
                                decoded,
                                converted,
                            };
                            let frame_out = Frame {
                                image,
                                timing: Some(timing),
                            };
                            let published = match &options.epoch {
                                Some((guard, epoch)) => guard.publish(*epoch, &frames, frame_out),
                                None => Some(frames.publish(frame_out)),
                            };
                            if let Some(replaced) = published {
                                options.counters.decoded(processing);
                                options.performance.record_decoded_frame(
                                    decoded, w as u32, h as u32, keyframe, processing,
                                );
                                if replaced {
                                    options.performance.record_dropped_present_frame();
                                    options.counters.dropped();
                                }
                                if let Some(cb) = &options.present_cb {
                                    cb(received_at);
                                }
                            }
                        }
                    }
                    Err(error) => {
                        frame.completion.complete(VideoDecodeResult::Error);
                        waiting_for_idr = true;
                        options.counters.dropped();
                        log::debug!("H.264 software decode failed (waiting for IDR): {error:?}");
                    }
                }
            }
        }
    }
    // Channel closed: complete any commands still queued so nothing is dropped silently.
    drain_as_invalid(&commands);
}

/// Read `len` bytes from `plane` row `y` starting at `start`, or `None` when
/// outside the plane. Bounds are checked before `Plane::row` so this never panics.
fn plane_slice(plane: &Plane, y: usize, start: usize, len: usize) -> Option<&[u8]> {
    if y >= plane.height || start.checked_add(len)? > plane.width {
        return None;
    }
    plane.row(y).get(start..start + len)
}

/// Convert a decoded farwing-h264 picture (either 4:2:0 or 4:4:4 chroma, with
/// crop offsets) to an RGBA `ColorImage` using `color` matrix and range.
///
/// Reads `planes` rows directly rather than relying on `pack_into` layout.
pub(crate) fn picture_to_rgba_into(
    picture: &Picture,
    color: ColorInfo,
    scratch: &mut Vec<u8>,
) -> egui::ColorImage {
    let c = picture.crop;
    let (w, h) = (c.width, c.height);
    scratch.clear();
    match picture.chroma {
        Chroma::Yuv444 => {
            scratch.reserve(w.saturating_mul(h).saturating_mul(3));
            for y in 0..h {
                match plane_slice(&picture.planes[0], c.top + y, c.left, w) {
                    Some(row) => scratch.extend_from_slice(row),
                    None => scratch.resize(scratch.len() + w, 0),
                }
            }
            for p in 1..3 {
                for y in 0..h {
                    match plane_slice(&picture.planes[p], c.top + y, c.left, w) {
                        Some(row) => scratch.extend_from_slice(row),
                        None => scratch.resize(scratch.len() + w, 128),
                    }
                }
            }
            color_convert::i444_to_rgba(scratch, w, h, w, h, color)
        }
        Chroma::Yuv420 => {
            let cw = w.div_ceil(2);
            let ch = h.div_ceil(2);
            scratch.reserve(w.saturating_mul(h).saturating_add(cw * ch * 2));
            for y in 0..h {
                match plane_slice(&picture.planes[0], c.top + y, c.left, w) {
                    Some(row) => scratch.extend_from_slice(row),
                    None => scratch.resize(scratch.len() + w, 0),
                }
            }
            for p in 1..3 {
                for cy in 0..ch {
                    let sy = (c.top + 2 * cy) / 2;
                    match plane_slice(&picture.planes[p], sy, c.left / 2, cw) {
                        Some(row) => scratch.extend_from_slice(row),
                        None => scratch.resize(scratch.len() + cw, 128),
                    }
                }
            }
            color_convert::i420_to_rgba(scratch, w, h, w, h, color)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farwing_client_core::media::video_color::{ColorMatrix, VideoColorSpace};
    use farwing_h264::picture::Crop;

    #[test]
    fn yuv444_crop_reads_g_b_r_rows_directly() {
        let crop = Crop {
            left: 3,
            top: 2,
            width: 8,
            height: 6,
        };
        let mut pic = Picture::new(16, 16, Chroma::Yuv444, crop).expect("valid 444 picture");
        // Fill entire planes with distinct markers, then overwrite crop with target color.
        for (p, outside) in [(0usize, 10u8), (1, 11), (2, 12)] {
            for y in 0..pic.planes[p].height {
                let row = pic.planes[p].row_mut(y);
                for cell in row.iter_mut() {
                    *cell = outside;
                }
            }
        }
        let (g, b, r) = (30u8, 117u8, 200u8);
        for y in crop.top..crop.top + crop.height {
            for x in crop.left..crop.left + crop.width {
                pic.planes[0].row_mut(y)[x] = g;
                pic.planes[1].row_mut(y)[x] = b;
                pic.planes[2].row_mut(y)[x] = r;
            }
        }
        let identity = ColorInfo::from(VideoColorSpace {
            primaries: 1,
            transfer: 13,
            matrix: 0,
            range: 2,
            hdr_metadata: None,
        });
        assert_eq!(identity.render.matrix, ColorMatrix::Identity);
        let mut scratch = Vec::new();
        let img = picture_to_rgba_into(&pic, identity, &mut scratch);
        assert_eq!(img.size, [crop.width, crop.height]);
        assert_eq!(img.pixels.len(), crop.width * crop.height);
        for px in &img.pixels {
            assert_eq!((px.r(), px.g(), px.b(), px.a()), (r, g, b, 255));
        }
    }

    #[test]
    fn yuv420_crop_matches_i420_reference() {
        let crop = Crop {
            left: 4,
            top: 4,
            width: 8,
            height: 6,
        };
        let mut pic = Picture::new(16, 16, Chroma::Yuv420, crop).expect("valid 420 picture");
        for y in 0..pic.planes[0].height {
            let row = pic.planes[0].row_mut(y);
            for (x, v) in row.iter_mut().enumerate() {
                *v = ((x * 3 + y * 5) % 200 + 16) as u8;
            }
        }
        for p in 1..3 {
            for y in 0..pic.planes[p].height {
                let row = pic.planes[p].row_mut(y);
                for (x, v) in row.iter_mut().enumerate() {
                    *v = ((x * 7 + y * 11 + p * 30) % 220 + 16) as u8;
                }
            }
        }
        // Pack expected I420 manually from the same crop coordinates.
        let mut packed = Vec::new();
        for y in crop.top..crop.top + crop.height {
            packed.extend_from_slice(&pic.planes[0].row(y)[crop.left..crop.left + crop.width]);
        }
        for p in 1..3 {
            for cy in 0..crop.height / 2 {
                let sy = (crop.top + 2 * cy) / 2;
                packed.extend_from_slice(
                    &pic.planes[p].row(sy)[crop.left / 2..crop.left / 2 + crop.width / 2],
                );
            }
        }
        let color = ColorInfo::from(VideoColorSpace {
            primaries: 1,
            transfer: 1,
            matrix: 1,
            range: 1,
            hdr_metadata: None,
        });
        let mut scratch = Vec::new();
        let direct = picture_to_rgba_into(&pic, color, &mut scratch);
        let reference = color_convert::i420_to_rgba(
            &packed,
            crop.width,
            crop.height,
            crop.width,
            crop.height,
            color,
        );
        assert_eq!(direct.as_raw(), reference.as_raw());
    }
}
