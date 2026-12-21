//! Host stream settings and the encoder chosen for a single track.
use super::super::{EncodingSettings, VideoConfig, format, parameters, send_control::SendControl};
use crate::features::stream_control::MAX_CUSTOM_BITRATE_MBPS;
use crate::i18n::t;
use crate::media::{
    capture::{Screen, Source},
    geometry::Tier,
};
use anyhow::{Context, Result};
use parameters::Quality;
use std::collections::HashSet;
use std::sync::Arc;

/// The host's quality of `quality`.
fn quality_of(quality: farwing_protocol::session::Quality) -> parameters::Quality {
    use farwing_protocol::session::Quality as Q;
    match quality {
        Q::Low => Quality::Tier(Tier::P720),
        Q::Standard => Quality::Tier(Tier::P1080),
        Q::High => Quality::Tier(Tier::P1440),
        Q::Ultra => Quality::Tier(Tier::P2160),
        Q::Auto => Quality::Auto,
        Q::Custom => Quality::Custom,
        Q::Lossless => Quality::Lossless,
    }
}

/// The frame rates a stream takes.
const FPS: std::ops::RangeInclusive<u32> = 1..=240;
/// The custom bitrates a stream takes (kbit/s).
const BITRATE_KBPS: std::ops::RangeInclusive<u32> = 1_000..=MAX_CUSTOM_BITRATE_MBPS * 1_000;

/// Whether the host takes `settings`.
pub fn valid(settings: &farwing_protocol::session::StreamSettings) -> bool {
    FPS.contains(&settings.fps)
        && (settings.quality != farwing_protocol::session::Quality::Custom
            || BITRATE_KBPS.contains(&settings.bitrate_kbps))
}

/// `config` asking for `settings`; `auto_start` is the tier automatic
/// quality starts from. The format is chosen separately ([`configure`]).
pub fn config_of(
    settings: &farwing_protocol::session::StreamSettings,
    auto_start: crate::media::geometry::Tier,
    mut config: VideoConfig,
) -> VideoConfig {
    use farwing_protocol::session::WeakNetwork;
    let fps = settings.fps.clamp(*FPS.start(), *FPS.end());
    config.fps = fps.min(config.maximum_fps.max(1));
    config.requested_fps = fps;
    config.fps_limit = fps;
    config.quality = quality_of(settings.quality);
    config.auto_tier = auto_start;
    config.bitrate = if settings.quality == farwing_protocol::session::Quality::Custom {
        settings
            .bitrate_kbps
            .clamp(*BITRATE_KBPS.start(), *BITRATE_KBPS.end())
            * 1_000
    } else {
        0
    };
    config.cursor_capture = settings.cursor;
    config.weak_network = match settings.weak_network {
        WeakNetwork::Bitrate => parameters::WeakNetwork::Bitrate,
        WeakNetwork::FrameRate => parameters::WeakNetwork::FrameRate,
    };
    config.cinema = settings.cinema;
    config.requested_codec = settings.codec.map(format::Codec::of);
    config
}

/// Choose the format of `config` for `screen`: the requested codec, 4:4:4
/// and HDR where they are possible.
pub fn configure(
    settings: &farwing_protocol::session::StreamSettings,
    screen: &Screen,
    config: &mut VideoConfig,
    negotiated: &format::Negotiated,
) -> Result<()> {
    let mut next = config_of(settings, config.auto_tier, *config);
    next.revision = next.revision.wrapping_add(1);
    negotiated.apply_requested(
        &mut next,
        if settings.chroma444 { 3 } else { 1 },
        settings.hdr,
        (screen.width, screen.height),
    )?;
    *config = next;
    tracing::info!(
        fps = config.fps,
        quality = ?config.quality,
        format = ?config.format,
        maximum = ?config.maximum,
        "host stream settings applied"
    );
    Ok(())
}

pub struct Prepared {
    pub screen: Screen,
    pub negotiated: Arc<format::Negotiated>,
    pub config: VideoConfig,
}
impl Prepared {
    pub fn new(
        options: &crate::session::host::ConnectOptions,
        screen: Screen,
        capabilities: &[format::Capability],
        settings: EncodingSettings,
        only: Option<format::Backend>,
        remembered: impl FnOnce(&str) -> Option<Tier>,
        resolve_gpu: impl FnOnce(Option<crate::media::selection::GpuId>) -> Option<u64>,
    ) -> Result<Self> {
        let local = settings.select(capabilities, only)?;
        let negotiated = Arc::new(format::Negotiated::new(
            &local,
            &options.decoders,
            settings,
            screen.render_adapter.unwrap_or(screen.adapter),
            resolve_gpu,
        )?);
        let auto_start =
            remembered(&options.device_id).unwrap_or(crate::media::geometry::Tier::P1080);
        let mut config = config_of(&options.stream, auto_start, VideoConfig::default());
        negotiated.apply_requested(
            &mut config,
            if options.stream.chroma444 { 3 } else { 1 },
            options.stream.hdr,
            (screen.width, screen.height),
        )?;
        tracing::info!(
            stream = ?options.stream,
            ?auto_start,
            requested_fps = config.requested_fps,
            maximum_fps = config.maximum_fps,
            effective_fps = config.fps,
            "host initial stream settings negotiated"
        );
        Ok(Self {
            screen,
            negotiated,
            config,
        })
    }
}

pub struct Selection<'a> {
    pub candidate: &'a format::Choice,
    pub tier_fps: u32,
    pub maximum_tier: Tier,
    pub budget_size: (u32, u32),
}

/// Select an encoder, skipping previously failed pipelines. A shared stream
/// first tries its exact format. Decoder throttling must not change the group key.
pub fn select<'a>(
    negotiated: &'a format::Negotiated,
    wanted: &mut VideoConfig,
    source: &Source,
    failed: &HashSet<(u64, format::Backend, format::Format)>,
    shared: bool,
    direct_lan: bool,
    control: &mut SendControl,
) -> Result<Selection<'a>> {
    let source_size = source.size();
    // Gate HDR on the screen's reported state, so the keys of members
    // agree; the pipeline checks its source again.
    negotiated.apply_source(wanted, source_size, source.hdr())?;
    // Lossless only over a direct LAN path, a screen of its own and never
    // through the forwarder or a relay; elsewhere the original picture.
    let lossless_path = direct_lan && !shared && source.screen().is_some();
    if wanted.quality == Quality::Lossless && !(lossless_path && wanted.color.is_lossless()) {
        wanted.quality = Quality::Tier(Tier::P2160);
    }
    if wanted.color.is_lossless() && wanted.quality != Quality::Lossless {
        wanted.color = format::Color::Sdr;
    }
    control.settings(wanted);
    let source_gpu = source.render_adapter();
    let candidate = shared
        .then(|| negotiated.candidate(wanted, source_size, source_gpu, failed, true))
        .flatten()
        .or_else(|| negotiated.candidate(wanted, source_size, source_gpu, failed, false))
        .context(t().features.peer_no_negotiated_encoder)?;
    wanted.format = candidate.capability.format;
    if wanted.color.is_lossless()
        && (candidate.capability.format != format::LOSSLESS
            || candidate.capability.backend != format::Backend::Nvidia)
    {
        // Not the lossless encoder after all: the original picture.
        wanted.quality = Quality::Tier(Tier::P2160);
        control.settings(wanted);
    }
    if wanted.format.depth < 10
        && !(wanted.color.is_lossless() && wanted.quality == Quality::Lossless)
    {
        wanted.color = format::Color::Sdr;
    }
    wanted.maximum = wanted.requested_maximum.map_or(candidate.maximum, |cap| {
        (
            candidate.maximum.0.min(cap.0),
            candidate.maximum.1.min(cap.1),
        )
    });
    wanted.fps = wanted.fps.min(candidate.fps).min(source.fps()).max(1);
    // The key uses the tier before this viewer's decoder cap and
    // weak-network strategy; those only lower the pipeline's frame rate.
    let tier_fps = wanted.fps;
    if wanted.receiver_fps > 0 {
        wanted.fps = wanted.fps.min(wanted.receiver_fps);
    }
    let maximum_tier = negotiated.maximum_tier(source_size, wanted.maximum);
    let budget_size =
        crate::media::geometry::fit_size(source_size.0, source_size.1, wanted.maximum);

    Ok(Selection {
        candidate,
        tier_fps,
        maximum_tier,
        budget_size,
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        EncoderMode,
        format::{Backend, Capability, Codec, Format},
    };
    use super::*;
    use crate::session::host::ConnectOptions;
    use farwing_protocol::session;

    fn screen() -> Screen {
        Screen {
            id: 1,
            device_name: "test".into(),
            display_name: String::new(),
            width: 1920,
            height: 1080,
            left: 0,
            top: 0,
            primary: true,
            fps: 60,
            dpi_scale: None,
            hdr: false,
            adapter: 1,
            render_adapter: None,
            identity: None,
        }
    }

    #[test]
    fn shared_tracks_prefer_the_exact_format_then_fall_back_with_decoder_limits() -> Result<()> {
        let avc = Capability {
            adapter: 1,
            backend: Backend::Intel,
            format: Format::AVC,
            maximum: (1280, 720),
        };
        let hevc = Capability {
            adapter: 2,
            backend: Backend::Nvidia,
            format: Format {
                codec: Codec::H265,
                ..Format::AVC
            },
            maximum: (3840, 2160),
        };
        let options = ConnectOptions {
            decoders: [session::Codec::H264, session::Codec::Hevc]
                .map(|codec| session::Decoder {
                    codec,
                    chroma444: false,
                    bit10: false,
                    width: 1920,
                    height: 1080,
                    hardware: true,
                    av1_visible_size: false,
                })
                .into(),
            stream: session::StreamSettings {
                fps: 120,
                codec: Some(session::Codec::H264),
                ..Default::default()
            },
            ..Default::default()
        };
        let local = [avc, hevc];
        let prepared = Prepared::new(
            &options,
            screen(),
            &local,
            EncodingSettings::default(),
            None,
            |_| Some(Tier::P720),
            |_| None,
        )?;
        let mut wanted = prepared.config;
        assert_eq!(wanted.format, Format::AVC);
        assert_eq!(wanted.auto_tier, Tier::P720);
        wanted.receiver_fps = 25;
        let mut failed = HashSet::new();
        let mut control = SendControl::default();
        let source = Source::Screen(prepared.screen);
        let pick = select(
            &prepared.negotiated,
            &mut wanted,
            &source,
            &failed,
            true,
            true,
            &mut control,
        )?;
        assert_eq!(pick.candidate.capability.adapter, 1);
        assert_eq!(pick.tier_fps, 60);
        assert_eq!(wanted.fps, 25);
        failed.insert((1, Backend::Intel, Format::AVC));
        let mut retry = prepared.config;
        retry.requested_maximum = Some((1600, 1200));
        let next = select(
            &prepared.negotiated,
            &mut retry,
            &source,
            &failed,
            true,
            true,
            &mut control,
        )?;
        assert_eq!(next.candidate.capability.adapter, 2);
        assert_eq!(retry.format.codec, Codec::H265);
        assert_eq!(retry.maximum, (1600, 1080));
        let software = EncodingSettings {
            mode: EncoderMode::Software,
            ..Default::default()
        };
        assert!(
            Prepared::new(
                &options,
                screen(),
                &local,
                software,
                None,
                |_| None,
                |_| None
            )
            .is_err()
        );
        Ok(())
    }
}
