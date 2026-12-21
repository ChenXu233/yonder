//! Verify advertised formats against an actual encoded picture.
use super::matches_output;
use crate::i18n::t;
use crate::media::capture::FrameSource;
use crate::media::encoding::{
    Backend, Capability, Codec, Color, Encoded, Format, QualityTarget, Rate,
};
use crate::media::geometry::Tier;
use crate::media::video_format::parse_stream_format;
use anyhow::{Context, Result, ensure};
use std::time::Duration;

const RATE: Rate = Rate {
    target: 2_000_000,
    peak: 2_000_000,
    fps: 30,
    tier: Tier::P720,
    quality_target: QualityTarget {
        bitrate: 2_000_000,
        fps: 30,
    },
    smooth: false,
};

/// One short-lived test encoder. The backend owns any transfer between devices.
pub trait Probe: Sized {
    type Device: Clone;
    type Frame;

    fn device(adapter: u64) -> Result<Self::Device>;
    fn size(frame: &Self::Frame) -> (u32, u32);
    fn open(
        device: &Self::Device,
        frame: &Self::Frame,
        backend: Backend,
        format: Format,
        rate: Rate,
        color: Color,
    ) -> Result<Self>;
    fn encode(
        &mut self,
        frame: &Self::Frame,
        timestamp_100ns: i64,
        active: &dyn Fn() -> bool,
    ) -> Result<Vec<Encoded>>;
    fn maximum_size(&self) -> (u32, u32);
}

/// Probe on the capture thread. Try the source adapter first, then the
/// remaining hardware in inventory order and finally software AVC.
pub fn probe<P: Probe>(
    source: &mut dyn FrameSource<Device = P::Device, Frame = P::Frame>,
    source_adapter: u64,
    mut hardware: Vec<(u64, Backend)>,
    active: impl Fn() -> bool,
) -> Result<Vec<Capability>> {
    hardware.sort_by_key(|(adapter, _)| *adapter != source_adapter);
    let mut devices = Vec::new();
    for (adapter, backend) in hardware {
        let device = if adapter == source_adapter {
            source.device().clone()
        } else {
            match P::device(adapter) {
                Ok(device) => device,
                Err(error) => {
                    tracing::debug!(%error, adapter, "encoder adapter unavailable");
                    continue;
                }
            }
        };
        devices.push((adapter, device, backend));
    }
    devices.push((source_adapter, source.device().clone(), Backend::Software));
    // A single owned sample of each depth suffices for every candidate.
    let mut samples = [None, None];
    let mut result = Vec::new();
    let mut last_failure = None;
    for (adapter, device, backend) in devices {
        for format in formats(backend) {
            ensure!(active(), "{}", t().features.encode_preparation_cancelled);
            let sample = &mut samples[usize::from(format.depth == 10)];
            let verified = verify::<P>(source, sample, &device, backend, format, &active);
            match verified {
                Ok(maximum) => {
                    let cap = Capability {
                        adapter,
                        backend,
                        format,
                        maximum,
                    };
                    tracing::debug!(
                        ?cap,
                        "host encoder capability verified from sequence header"
                    );
                    result.push(cap);
                }
                Err(error) => {
                    tracing::debug!(?backend, ?format, %error, "host encoder capability rejected");
                    last_failure = Some(format!("{error:#}"));
                }
            }
        }
    }
    let text = &t().features;
    ensure!(
        samples.iter().any(Option::is_some),
        "{}",
        (text.encode_desktop_no_frame)(
            last_failure
                .as_deref()
                .unwrap_or(text.encode_no_first_frame)
        )
    );
    ensure!(
        !result.is_empty(),
        "{}",
        (text.encode_no_encoder)(last_failure.as_deref().unwrap_or(text.encode_no_candidate))
    );
    Ok(result)
}

fn formats(backend: Backend) -> impl Iterator<Item = Format> {
    [Codec::H264, Codec::H265, Codec::Av1]
        .into_iter()
        .flat_map(|codec| {
            [1, 3].into_iter().flat_map(move |chroma| {
                [8, 10].into_iter().map(move |depth| Format {
                    codec,
                    chroma,
                    depth,
                })
            })
        })
        .filter(move |&format| match backend {
            Backend::Software => format == Format::AVC,
            _ => backend.accepts(format),
        })
}

fn verify<P: Probe>(
    source: &mut dyn FrameSource<Device = P::Device, Frame = P::Frame>,
    sample: &mut Option<P::Frame>,
    device: &P::Device,
    backend: Backend,
    format: Format,
    active: &dyn Fn() -> bool,
) -> Result<(u32, u32)> {
    let hdr = format.depth == 10;
    if sample.is_none() {
        for _ in 0..20 {
            ensure!(active(), "{}", t().features.encode_preparation_cancelled);
            if let Some(frame) = source.next(50, RATE.tier, false, hdr, (1280, 720))? {
                *sample = Some(frame);
                break;
            }
        }
    }
    let frame = sample
        .as_ref()
        .context(t().features.encode_no_desktop_frame)?;
    let size = P::size(frame);
    let color = if hdr { Color::Hdr } else { Color::Sdr };
    let mut encoder = P::open(device, frame, backend, format, RATE, color)?;
    for i in 0..20 {
        ensure!(active(), "{}", t().features.encode_preparation_cancelled);
        let frames = encoder.encode(frame, i * 333_333, active)?;
        if let Some(actual) = frames
            .iter()
            .find_map(|frame| parse_stream_format(format.codec.media(), &frame.data))
        {
            ensure!(
                matches_output(&actual, format, size),
                "{}",
                t().features.encode_format_mismatch
            );
            return Ok(encoder.maximum_size());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    anyhow::bail!("{}", t().features.encode_no_sequence_header)
}

#[cfg(test)]
#[test]
fn software_is_probed_only_for_avc_and_unsupported_hardware_formats_are_skipped() {
    assert_eq!(
        formats(Backend::Software).collect::<Vec<_>>(),
        [Format::AVC]
    );
    let nvidia: Vec<_> = formats(Backend::Nvidia).collect();
    assert_eq!(nvidia[0], Format::AVC);
    assert!(
        !nvidia
            .iter()
            .any(|fmt| fmt.codec == Codec::H264 && fmt.depth == 10)
    );
    assert!(
        !nvidia
            .iter()
            .any(|fmt| fmt.codec == Codec::Av1 && fmt.chroma == 3)
    );
    assert!(formats(Backend::Intel).any(|fmt| fmt.codec == Codec::Av1 && fmt.chroma == 3));
}
