//! Native resources used by one shared capture and encoding thread.
use super::encode_group::{Group, Key};
use crate::media::encoding::{Backend, Color, Encoded, Format, FrameControl, Rate};
use crate::platform::{capture, encoder, source, transfer};
use anyhow::Result;
use farwing_client_core::media::publish::pipeline;
pub(crate) use pipeline::Start;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub(super) fn spawn(group: Arc<Group>, start: Start) {
    pipeline::spawn::<Windows>(group, start);
}

// Drop the cached device before COM, and retain the last successful device
// for reconnect only after the encoder and any transfer guards have gone.
struct Windows {
    encoding_device: Option<(u64, source::Device)>,
    runtime: encoder::Runtime,
    _activity: source::Work,
    reconnect: Reconnect,
}

/// The device the last encoder used: when the pipeline ends it keeps the
/// driver loaded until a fresh device is ready for a reconnect
/// (`capture::keep_for_reconnect`).
struct Reconnect(Option<(u64, source::Device)>);

impl Drop for Reconnect {
    fn drop(&mut self) {
        if let Some((adapter, device)) = self.0.take() {
            capture::keep_for_reconnect(adapter, device);
        }
    }
}

impl pipeline::Backend for Windows {
    type Device = source::Device;
    type Texture = ID3D11Texture2D;
    type Encoder = encoder::Encoder;
    type Transfer = transfer::Transfer;
    type Delivery = transfer::Delivery;

    fn new() -> Result<Self> {
        let activity = source::Work::new();
        Ok(Self {
            runtime: encoder::Runtime::new()?,
            _activity: activity,
            reconnect: Reconnect(None),
            encoding_device: None,
        })
    }

    fn open(
        &mut self,
        descriptor: &capture::Source,
        gpu_compatibility: bool,
    ) -> Result<Box<source::FrameSource>> {
        self.runtime.begin_gpu_work(gpu_compatibility);
        source::open(descriptor)
    }

    fn encoding_device(
        &mut self,
        source: &source::Device,
        descriptor: &capture::Source,
        key: &Key,
    ) -> Result<source::Device> {
        // NVENC needs its own context even on the capture adapter. The transfer
        // orders pre-processing before encoding on that context.
        let isolated_nvenc = key.backend == Backend::Nvidia;
        if key.backend == Backend::Software
            || (!isolated_nvenc && key.adapter == descriptor.adapter())
        {
            return Ok(source.clone());
        }
        if let Some((adapter, device)) = &self.encoding_device
            && *adapter == key.adapter
        {
            return Ok(device.clone());
        }
        let (device, _) = capture::create_device(key.adapter)?;
        tracing::info!(
            source_adapter = descriptor.adapter(),
            encoder_adapter = key.adapter,
            isolated_nvenc,
            "host encoding device created independently of capture"
        );
        self.encoding_device = Some((key.adapter, device.clone()));
        Ok(device)
    }

    fn open_encoder(
        &mut self,
        device: &source::Device,
        key: &Key,
        size: (u32, u32),
        initial: Rate,
        color: Color,
    ) -> Result<encoder::Encoder> {
        let active = if key.backend == Backend::Software {
            encoder::Encoder::software_format(device, size, key.format, initial)?
        } else {
            encoder::Encoder::hardware_format(device, size, key.format, initial, color)?
        };
        self.reconnect.0 = Some((key.adapter, device.clone()));
        Ok(active)
    }

    fn device_lost(device: &source::Device) -> bool {
        source::device_lost(device)
    }

    fn reset_device(&mut self) {
        self.encoding_device = None;
    }

    fn transfer(
        transfer: &mut Option<transfer::Transfer>,
        source: &source::Device,
        destination: &source::Device,
        frame: &capture::Frame,
        stop: &AtomicBool,
    ) -> Result<Option<transfer::Delivery>> {
        if transfer
            .as_ref()
            .is_none_or(|t| !t.matches(source, destination, frame))
        {
            *transfer = Some(transfer::Transfer::new(source, destination, frame)?);
        }
        transfer
            .as_mut()
            .unwrap()
            .copy(frame, || !stop.load(Ordering::Acquire))
    }
}

impl AsRef<capture::Frame> for transfer::Delivery {
    fn as_ref(&self) -> &capture::Frame {
        &self.frame
    }
}

impl pipeline::Encoder<Windows> for encoder::Encoder {
    fn implementation(&self) -> i32 {
        self.implementation()
    }
    fn maximum_size(&self) -> (u32, u32) {
        self.maximum_size()
    }
    fn ltr_slots(&self) -> u8 {
        self.ltr_slots()
    }
    fn reconfigure_stream(
        &mut self,
        device: &source::Device,
        size: (u32, u32),
        format: Format,
        initial: Rate,
        color: Color,
    ) -> Result<bool> {
        self.reconfigure_stream(device, size, format, initial, color)
    }
    fn configure_rate(&mut self, rate: Rate) -> Result<bool> {
        self.configure_rate(rate)
    }
    fn encode_with(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp_100ns: i64,
        control: FrameControl,
        stop: &Arc<AtomicBool>,
    ) -> Result<Vec<Encoded>> {
        self.encode_with(texture, timestamp_100ns, control, stop)
    }
}
