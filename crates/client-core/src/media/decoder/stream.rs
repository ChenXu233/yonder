//! Per-stream decoder admission and initialization, independent of the decoder backend.
use super::{VideoCodec, VideoFormatSignature};
use bytes::Bytes;

const DECODER_INFLIGHT_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, Default)]
pub struct DecoderCutoverDecision {
    pub drop_frame: bool,
    pub request_keyframe: bool,
    pub reset_decoder: bool,
    pub hard_reset: bool,
    pub source_changed: bool,
    pub resolution_changed: bool,
    pub pressure_recovery: bool,
}

#[derive(Default)]
pub struct DecoderCutoverState {
    waiting_for_keyframe: bool,
    pressure_recovery: bool,
    current_source_id: Option<u16>,
    coded_size: Option<(u32, u32)>,
    generation: u32,
}

impl DecoderCutoverState {
    pub fn evaluate(
        &mut self,
        keyframe: bool,
        source_id: Option<u16>,
        format: Option<VideoFormatSignature>,
    ) -> DecoderCutoverDecision {
        if self.pressure_recovery && !keyframe {
            return DecoderCutoverDecision {
                drop_frame: true,
                pressure_recovery: true,
                ..Default::default()
            };
        }

        let source_changed = source_id
            .zip(self.current_source_id)
            .is_some_and(|(source, previous)| source != previous);
        if !keyframe && (self.waiting_for_keyframe || source_changed) {
            let request_keyframe = !self.waiting_for_keyframe;
            self.waiting_for_keyframe = true;
            return DecoderCutoverDecision {
                drop_frame: true,
                request_keyframe,
                source_changed,
                ..Default::default()
            };
        }

        let pressure_recovery = self.pressure_recovery;
        let mut resolution_changed = false;
        if keyframe {
            // Even a keyframe on the same stream invalidates earlier callbacks.
            self.generation = self.generation.wrapping_add(1);
            self.pressure_recovery = false;
            self.waiting_for_keyframe = false;
            if let Some(size) = format.and_then(coded_size) {
                resolution_changed = self.coded_size.replace(size).is_some_and(|old| old != size);
            }
        }
        if let Some(source) = source_id {
            self.current_source_id = Some(source);
        }

        DecoderCutoverDecision {
            reset_decoder: keyframe,
            hard_reset: pressure_recovery || source_changed || resolution_changed,
            source_changed,
            resolution_changed,
            pressure_recovery,
            ..Default::default()
        }
    }

    pub fn replace_instance(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Default::default()
        };
    }

    /// Request one keyframe when outstanding inputs exceed the decoder budget.
    pub fn note_inflight_pressure(&mut self, inflight: usize, keyframe: bool) -> bool {
        if keyframe || self.pressure_recovery || inflight <= DECODER_INFLIGHT_LIMIT {
            return false;
        }
        self.pressure_recovery = true;
        true
    }

    pub const fn token(&self, frame_index: u32) -> i64 {
        ((self.generation as u64) << 32 | frame_index as u64) as i64
    }
}

/// Open at the visible size used by decoder reconfiguration, so the first
/// cropped keyframe does not immediately replace an identical decoder.
pub fn initial_geometry(format: Option<VideoFormatSignature>, fallback: (u32, u32)) -> (u32, u32) {
    match format {
        Some(f) if f.visible_width > 0 && f.visible_height > 0 => {
            (f.visible_width, f.visible_height)
        }
        Some(f) => coded_size(f).unwrap_or(fallback),
        None => fallback,
    }
}

fn coded_size(format: VideoFormatSignature) -> Option<(u32, u32)> {
    (format.coded_width > 0 && format.coded_height > 0)
        .then_some((format.coded_width, format.coded_height))
}

/// Extract Annex-B parameter sets (H.264 SPS/PPS, H.265 VPS/SPS/PPS) from an
/// assembled frame, preserving start codes. The first complete keyframe
/// supplies these independently of the selected decoder backend.
pub fn extract_parameter_sets(codec: VideoCodec, data: &[u8]) -> Option<Bytes> {
    if codec == VideoCodec::Av1 {
        return crate::media::av1::parameters(data);
    }
    fn nal_start(data: &[u8], at: usize) -> bool {
        at + 3 <= data.len() && data[at] == 0 && data[at + 1] == 0 && data[at + 2] == 1
            || at + 4 <= data.len()
                && data[at] == 0
                && data[at + 1] == 0
                && data[at + 2] == 0
                && data[at + 3] == 1
    }
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while cursor + 3 <= data.len() {
        if !nal_start(data, cursor) {
            cursor += 1;
            continue;
        }
        let payload = cursor + if data[cursor + 2] == 1 { 3 } else { 4 };
        let mut end = payload;
        while end < data.len() && !nal_start(data, end) {
            end += 1;
        }
        let nal = &data[payload..end];
        if let Some(&header) = nal.first() {
            let keep = match codec {
                VideoCodec::H264 => matches!(header & 0x1f, 7 | 8),
                VideoCodec::H265 => matches!((header >> 1) & 0x3f, 32..=34),
                VideoCodec::Av1 => false,
            };
            if keep {
                out.extend_from_slice(&data[cursor..end]);
            }
        }
        cursor = end;
    }
    (!out.is_empty()).then(|| Bytes::from(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: VideoFormatSignature = VideoFormatSignature {
        coded_width: 1920,
        coded_height: 1088,
        visible_width: 1920,
        visible_height: 1080,
        crop_left: 0,
        crop_top: 0,
        chroma_format_idc: 1,
        bit_depth_luma: 8,
        bit_depth_chroma: 8,
    };

    #[test]
    fn a_new_source_waits_for_a_keyframe_and_requests_it_once() {
        let mut state = DecoderCutoverState::default();
        state.evaluate(true, Some(1), None);
        let original = state.token(0);
        let change = state.evaluate(false, Some(2), None);
        assert!(change.source_changed && change.drop_frame && change.request_keyframe);
        assert!(!change.reset_decoder);
        for source in [Some(2), None, Some(1)] {
            let waiting = state.evaluate(false, source, None);
            assert!(waiting.drop_frame && !waiting.request_keyframe);
            assert_eq!(state.token(0), original);
        }
        let switched = state.evaluate(true, Some(2), None);
        assert!(switched.source_changed && switched.hard_reset && switched.reset_decoder);
        assert!(!switched.drop_frame);
        assert_ne!(state.token(0), original);
        assert!(!state.evaluate(false, Some(2), None).drop_frame);
    }

    #[test]
    fn every_keyframe_advances_the_generation_but_only_coded_size_changes_force_a_reset() {
        let mut state = DecoderCutoverState::default();
        let first = state.evaluate(true, None, Some(HD));
        assert!(first.reset_decoder && !first.hard_reset);
        let before = state.token(17);
        let crop = VideoFormatSignature {
            visible_height: 1072,
            ..HD
        };
        let cropped = state.evaluate(true, None, Some(crop));
        assert!(cropped.reset_decoder && !cropped.resolution_changed && !cropped.hard_reset);
        assert_ne!(state.token(17), before);
        let next = VideoFormatSignature {
            coded_height: 1072,
            ..crop
        };
        assert!(!state.evaluate(false, None, Some(next)).resolution_changed);
        let resized = state.evaluate(true, None, Some(next));
        assert!(resized.hard_reset && resized.resolution_changed);
    }

    #[test]
    fn pressure_recovery_waits_for_a_keyframe_and_replacement_forgets_the_old_stream() {
        let mut state = DecoderCutoverState::default();
        state.evaluate(true, Some(1), Some(HD));
        assert!(!state.note_inflight_pressure(100, false));
        assert!(!state.note_inflight_pressure(101, true));
        assert!(state.note_inflight_pressure(101, false));
        assert!(!state.note_inflight_pressure(102, false));
        let dropped = state.evaluate(false, Some(2), None);
        assert!(dropped.pressure_recovery && dropped.drop_frame && !dropped.request_keyframe);
        let resumed = state.evaluate(true, Some(1), None);
        assert!(resumed.pressure_recovery && resumed.hard_reset && !resumed.source_changed);
        assert!(!state.evaluate(false, Some(1), None).drop_frame);

        let old = state.token(42);
        assert!(state.note_inflight_pressure(101, false));
        state.replace_instance();
        assert_ne!(state.token(42), old);
        assert!(!state.evaluate(false, Some(2), None).drop_frame);
    }

    #[test]
    fn initial_size_prefers_visible_then_coded_then_the_startup_hint() {
        let hint = (640, 360);
        assert_eq!(initial_geometry(Some(HD), hint), (1920, 1080));
        let cropped = VideoFormatSignature {
            visible_width: 0,
            ..HD
        };
        assert_eq!(initial_geometry(Some(cropped), hint), (1920, 1088));
        let incomplete = VideoFormatSignature {
            coded_height: 0,
            ..cropped
        };
        assert_eq!(initial_geometry(Some(incomplete), hint), hint);
        assert_eq!(initial_geometry(None, hint), hint);
    }

    #[test]
    fn parameter_sets_keep_their_prefixes_and_exclude_picture_payloads() {
        let avc = [
            0, 0, 0, 1, 0x67, 0x42, 0, 0, 1, 0x68, 0xce, 0, 0, 1, 0x65, 0x88,
        ];
        assert_eq!(
            extract_parameter_sets(VideoCodec::H264, &avc).as_deref(),
            Some(&avc[..11])
        );
        let hevc = [
            0, 0, 1, 0x40, 1, 0, 0, 1, 0x42, 1, 0, 0, 0, 1, 0x44, 1, 0, 0, 1, 0x26, 1,
        ];
        assert_eq!(
            extract_parameter_sets(VideoCodec::H265, &hevc).as_deref(),
            Some(&hevc[..16])
        );
        let av1 = [0x12, 0, 0x0a, 1, 0x80, 0x32, 1, 0x80];
        assert_eq!(
            extract_parameter_sets(VideoCodec::Av1, &av1).as_deref(),
            Some(&av1[2..5])
        );
        assert!(extract_parameter_sets(VideoCodec::H264, &avc[11..]).is_none());
    }
}
