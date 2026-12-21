//! The microphone for voice (`docs/protocol/chat-design.md` §7.4).
//!
//! The microphone comes in at its own rate, goes to 48 kHz mono and
//! through WebRTC's audio processing (sonora, its Rust port): a high-pass,
//! the echo canceller (AEC3) with what the call's output device plays as
//! the reference (its loopback, so other programs' sound there counts
//! too), noise suppression and gain control. The "AI" noise level runs
//! RNNoise (nnnoiseless) in place of WebRTC's noise suppression. Out come
//! 10-ms mono blocks at 48 kHz.

use anyhow::{Context, Result, anyhow, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_queue::ArrayQueue;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::BLOCK;
use farwing_client_core::features::voice::settings::Noise;
use farwing_client_core::i18n::t;

const RATE: u32 = 48_000;

#[derive(Clone, Debug, PartialEq)]
pub struct CaptureConfig {
    /// An input endpoint's ID; `None`: the system's default.
    pub input: Option<String>,
    /// The output whose sound is the echo (the call's output).
    pub output: Option<String>,
    pub echo: bool,
    pub noise: Noise,
    pub gain: bool,
    /// A test tone instead of the microphone (Hz).
    pub tone: Option<f32>,
}

pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub blocks: Arc<ArrayQueue<[f32; BLOCK]>>,
    /// The last block's peak (f32 bits), for a meter.
    peak: Arc<AtomicU32>,
    error: Arc<Mutex<Option<String>>>,
}

/// An audio endpoint: its ID and name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
}

/// The active inputs (`input`) or outputs.
pub fn endpoints(input: bool) -> Vec<Endpoint> {
    let host = cpal::default_host();
    let devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    };
    devices
        .map(|list| {
            list.filter_map(|d| {
                Some(Endpoint {
                    id: d.id().ok()?.id().to_owned(),
                    name: d.description().ok()?.name().to_owned(),
                })
            })
            .collect()
        })
        .unwrap_or_default()
}

impl Capture {
    pub fn start(config: CaptureConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let blocks = Arc::new(ArrayQueue::new(50));
        let peak = Arc::new(AtomicU32::new(0));
        let error = Arc::new(Mutex::new(None));
        let thread = {
            let (stop, blocks, peak, error) =
                (stop.clone(), blocks.clone(), peak.clone(), error.clone());
            std::thread::Builder::new()
                .name("voice-capture".into())
                .spawn(move || {
                    let mut out = Output::new(&config, blocks, peak);
                    let result = if let Some(hz) = config.tone {
                        tone(hz, &stop, &mut out)
                    } else {
                        microphone(&config, &stop, &mut out)
                    };
                    if let Err(e) = result {
                        tracing::warn!(error = %format!("{e:#}"), "voice capture failed");
                        *error.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!("{e:#}"));
                    }
                })
                .ok()
        };
        Self {
            stop,
            thread,
            blocks,
            peak,
            error,
        }
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where captured samples go: resampled to 48 kHz, cut into blocks,
/// processed, denoised when asked.
struct Output {
    resampler: Option<(u32, crate::dsp::Resampler)>,
    pending: Vec<f32>,
    processing: Option<sonora::AudioProcessing>,
    denoise: Option<Box<nnnoiseless::DenoiseState<'static>>>,
    blocks: Arc<ArrayQueue<[f32; BLOCK]>>,
    peak: Arc<AtomicU32>,
    stereo_in: Vec<f32>,
    stereo_out: Vec<f32>,
    /// A reference block split into channels, and where its copy goes.
    render: [Vec<f32>; 2],
    render_out: [Vec<f32>; 2],
}

impl Output {
    fn new(
        config: &CaptureConfig,
        blocks: Arc<ArrayQueue<[f32; BLOCK]>>,
        peak: Arc<AtomicU32>,
    ) -> Self {
        use sonora::config::{
            AdaptiveDigital, EchoCanceller, GainController2, HighPassFilter, NoiseSuppression,
            NoiseSuppressionLevel,
        };
        let processing = config.tone.is_none().then(|| {
            let settings = sonora::Config {
                high_pass_filter: Some(HighPassFilter::default()),
                echo_canceller: config.echo.then(EchoCanceller::default),
                noise_suppression: (config.noise == Noise::Standard).then(|| NoiseSuppression {
                    level: NoiseSuppressionLevel::High,
                    ..Default::default()
                }),
                gain_controller2: config.gain.then(|| GainController2 {
                    adaptive_digital: Some(AdaptiveDigital::default()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            sonora::AudioProcessing::builder()
                .config(settings)
                .capture_config(sonora::StreamConfig::new(RATE, 1))
                .render_config(sonora::StreamConfig::new(RATE, 2))
                .build()
        });
        Self {
            resampler: None,
            pending: Vec::with_capacity(BLOCK * 4),
            processing,
            denoise: (config.noise == Noise::Ai).then(nnnoiseless::DenoiseState::new),
            blocks,
            peak,
            stereo_in: Vec::new(),
            stereo_out: vec![0.0; 8192],
            render: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
            render_out: [vec![0.0; BLOCK], vec![0.0; BLOCK]],
        }
    }

    /// 10 ms of what the call's output device plays (interleaved stereo,
    /// 48 kHz): the echo canceller's reference.
    fn render(&mut self, block: &[f32; BLOCK * 2]) {
        let Some(processing) = self.processing.as_mut() else {
            return;
        };
        for (i, pair) in block.chunks_exact(2).enumerate() {
            self.render[0][i] = pair[0];
            self.render[1][i] = pair[1];
        }
        let [left, right] = &mut self.render_out;
        let _ =
            processing.process_render_f32(&[&self.render[0], &self.render[1]], &mut [left, right]);
    }

    /// Mono samples at `rate`.
    fn push(&mut self, samples: &[f32], rate: u32) -> Result<()> {
        if rate == RATE {
            self.pending.extend_from_slice(samples);
        } else {
            if self.resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                self.resampler = Some((rate, crate::dsp::Resampler::with_rates(rate, RATE)?));
            }
            let (_, resampler) = self.resampler.as_mut().expect("set above");
            // The resampler takes interleaved stereo.
            self.stereo_in.clear();
            self.stereo_in.extend(samples.iter().flat_map(|s| [*s, *s]));
            let mut offset = 0;
            while offset < self.stereo_in.len() {
                let (used, made) =
                    resampler.process(&self.stereo_in[offset..], &mut self.stereo_out)?;
                self.pending
                    .extend(self.stereo_out[..made].chunks_exact(2).map(|p| p[0]));
                if used == 0 && made == 0 {
                    break;
                }
                offset += used;
            }
        }
        while self.pending.len() >= BLOCK {
            let mut block = [0f32; BLOCK];
            block.copy_from_slice(&self.pending[..BLOCK]);
            self.pending.drain(..BLOCK);
            if let Some(processing) = self.processing.as_mut() {
                let mut processed = [0f32; BLOCK];
                if processing
                    .process_capture_f32(&[&block], &mut [&mut processed])
                    .is_ok()
                {
                    block = processed;
                }
            }
            if let Some(state) = self.denoise.as_mut() {
                // RNNoise works on 16-bit sample values.
                let input: Vec<f32> = block.iter().map(|s| s * 32768.0).collect();
                let mut output = [0f32; BLOCK];
                state.process_frame(&mut output, &input);
                for (b, o) in block.iter_mut().zip(output) {
                    *b = (o / 32768.0).clamp(-1.0, 1.0);
                }
            }
            let peak = block.iter().fold(0f32, |m, s| m.max(s.abs()));
            self.peak.store(peak.to_bits(), Ordering::Relaxed);
            self.blocks.force_push(block);
        }
        Ok(())
    }
}

fn tone(hz: f32, stop: &AtomicBool, out: &mut Output) -> Result<()> {
    let start = Instant::now();
    let mut sent: u64 = 0;
    let mut phase = 0f32;
    let step = hz * std::f32::consts::TAU / RATE as f32;
    while !stop.load(Ordering::Acquire) {
        let due = (start.elapsed().as_millis() / 10) as u64;
        while sent < due {
            let block: Vec<f32> = (0..BLOCK)
                .map(|_| {
                    phase = (phase + step) % std::f32::consts::TAU;
                    phase.sin() * 0.25
                })
                .collect();
            out.push(&block, RATE)?;
            sent += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// The microphone (cpal, shared mode), processed.
fn microphone(config: &CaptureConfig, stop: &AtomicBool, out: &mut Output) -> Result<()> {
    let host = cpal::default_host();
    let device = match &config.input {
        Some(id) => host
            .input_devices()?
            .find(|d| d.id().ok().is_some_and(|i| i.id() == id))
            .or_else(|| host.default_input_device()),
        None => host.default_input_device(),
    }
    .ok_or_else(|| anyhow!("{}", t().voice.no_microphone))?;
    let supported = device.default_input_config().context("microphone format")?;
    let stream_config = supported.config();
    let channels = stream_config.channels as usize;
    let rate = stream_config.sample_rate;
    ensure!(channels > 0, "microphone without channels");
    let queue: Arc<ArrayQueue<Vec<f32>>> = Arc::new(ArrayQueue::new(64));
    let failed = Arc::new(AtomicBool::new(false));
    let stream = {
        let (queue, failed) = (queue.clone(), failed.clone());
        let on_error = move |e: cpal::Error| {
            if e.kind() != cpal::ErrorKind::Xrun {
                failed.store(true, Ordering::Release);
            }
        };
        macro_rules! build {
            ($t:ty) => {
                device.build_input_stream(
                    stream_config.clone(),
                    move |data: &[$t], _| {
                        let mono: Vec<f32> = data
                            .chunks_exact(channels)
                            .map(|f| {
                                f.iter()
                                    .map(|s| <f32 as cpal::FromSample<$t>>::from_sample_(*s))
                                    .sum::<f32>()
                                    / channels as f32
                            })
                            .collect();
                        queue.force_push(mono);
                    },
                    on_error,
                    None,
                )
            };
        }
        match supported.sample_format() {
            cpal::SampleFormat::F32 => build!(f32),
            cpal::SampleFormat::I16 => build!(i16),
            cpal::SampleFormat::I32 => build!(i32),
            cpal::SampleFormat::F64 => build!(f64),
            other => return Err(anyhow!("microphone format {other}")),
        }?
    };
    // Without its reference the echo canceller has nothing to work with;
    // the rest of the processing goes on.
    let reference = if config.echo
        && let Some(hooks) = super::hooks()
    {
        match hooks.echo_reference(config.output.as_deref()) {
            Ok(reference) => reference,
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "no echo reference; echo cancellation off");
                None
            }
        }
    } else {
        None
    };
    stream.play()?;
    tracing::info!(
        rate,
        channels,
        echo = reference.is_some(),
        noise = ?config.noise,
        gain = config.gain,
        "voice microphone started"
    );
    while !stop.load(Ordering::Acquire) {
        ensure!(
            !failed.load(Ordering::Acquire),
            "{}",
            t().voice.microphone_lost
        );
        // What played first, then what the microphone heard.
        if let Some(blocks) = &reference {
            while let Some(block) = blocks.pop() {
                out.render(&block);
            }
        }
        while let Some(samples) = queue.pop() {
            out.push(&samples, rate)?;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn synthetic_capture_queues_whole_blocks_and_reports_the_peak() -> Result<()> {
    let blocks = Arc::new(ArrayQueue::new(4));
    let peak = Arc::new(AtomicU32::new(0));
    let mut output = Output::new(
        &CaptureConfig {
            input: None,
            output: None,
            echo: true,
            noise: Noise::Standard,
            gain: true,
            tone: Some(440.0),
        },
        blocks.clone(),
        peak.clone(),
    );
    output.push(&[0.25; BLOCK / 2], RATE)?;
    assert!(blocks.is_empty());
    output.push(&[-0.5; BLOCK / 2], RATE)?;
    let block = blocks.pop().unwrap();
    assert_eq!(&block[..BLOCK / 2], &[0.25; BLOCK / 2]);
    assert_eq!(&block[BLOCK / 2..], &[-0.5; BLOCK / 2]);
    assert_eq!(f32::from_bits(peak.load(Ordering::Relaxed)), 0.5);
    Ok(())
}
