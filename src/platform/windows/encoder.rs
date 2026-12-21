//! Hardware first; negotiated Rust software codecs share the capture lifecycle.
use crate::i18n::t;
use anyhow::{Result, ensure};
use windows::{
    Win32::{Graphics::Direct3D11::*, System::Com::*},
    core::Interface,
};

use farwing_client_core::media::publish::encoder::{self as policy, hardware_backend};
pub(crate) use policy::SwitchCandidate;

#[cfg(feature = "host")]
pub(crate) fn probe(
    source: &mut super::source::FrameSource,
    is_active: impl Fn() -> bool,
) -> Result<Vec<super::format::Capability>> {
    let desc = unsafe {
        source
            .device()
            .cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice>()?
            .GetAdapter()?
            .GetDesc()?
    };
    let adapter =
        (u64::from(desc.AdapterLuid.HighPart as u32) << 32) | u64::from(desc.AdapterLuid.LowPart);
    let hardware = super::graphics::encoding_adapters()?
        .into_iter()
        .filter_map(|gpu| Some((gpu.luid, hardware_backend(gpu.vendor)?)))
        .collect();
    policy::probe::<Probe>(source, adapter, hardware, is_active)
}

#[cfg(feature = "host")]
struct Probe {
    encoder: Encoder,
    transfer: Option<super::transfer::Transfer>,
}

#[cfg(feature = "host")]
impl policy::Probe for Probe {
    type Device = ID3D11Device;
    type Frame = super::capture::Frame;

    fn device(adapter: u64) -> Result<Self::Device> {
        Ok(super::capture::create_device(adapter)?.0)
    }

    fn size(frame: &Self::Frame) -> (u32, u32) {
        (frame.width, frame.height)
    }

    fn open(
        device: &Self::Device,
        frame: &Self::Frame,
        backend: super::format::Backend,
        format: super::format::Format,
        rate: super::format::Rate,
        color: super::format::Color,
    ) -> Result<Self> {
        let sample_device: ID3D11Device = unsafe { frame.texture.GetDevice()? };
        let transfer = if device != &sample_device {
            Some(super::transfer::Transfer::new(
                &sample_device,
                device,
                frame,
            )?)
        } else {
            None
        };
        let size = Self::size(frame);
        let encoder = if backend == super::format::Backend::Software {
            Encoder::software_format(device, size, format, rate)?
        } else {
            Encoder::hardware_format(device, size, format, rate, color)?
        };
        Ok(Self { encoder, transfer })
    }

    fn encode(
        &mut self,
        frame: &Self::Frame,
        timestamp: i64,
        active: &dyn Fn() -> bool,
    ) -> Result<Vec<Encoded>> {
        let delivery = if let Some(transfer) = self.transfer.as_mut() {
            let Some(delivery) = transfer.copy(frame, active)? else {
                return Ok(Vec::new());
            };
            Some(delivery)
        } else {
            None
        };
        self.encoder.encode(
            delivery
                .as_ref()
                .map_or(&frame.texture, |d| &d.frame.texture),
            timestamp,
            true,
        )
    }

    fn maximum_size(&self) -> (u32, u32) {
        self.encoder.maximum_size()
    }
}

// Driver busy paths use the SDK's bounded spin/yield/backoff schedule.
pub(super) fn retry_pause(attempt: usize) {
    match attempt {
        0..=3 => std::hint::spin_loop(),
        4..=7 => std::thread::yield_now(),
        _ => std::thread::sleep(std::time::Duration::from_millis(
            1u64 << (attempt - 8).min(3),
        )),
    }
}

pub(crate) struct Runtime {
    _scheduling: Option<super::gpu_scheduling::Lease>,
}
impl Runtime {
    pub(crate) fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        }
        Ok(Self { _scheduling: None })
    }
    /// Keep scheduling through capture replacement and encoder teardown.
    pub(crate) fn with_gpu_compatibility(compatible: bool) -> Result<Self> {
        let mut runtime = Self::new()?;
        runtime.begin_gpu_work(compatible);
        Ok(runtime)
    }
    pub(crate) fn begin_gpu_work(&mut self, compatible: bool) {
        self._scheduling
            .get_or_insert_with(|| super::gpu_scheduling::Lease::with_compatibility(compatible));
    }
    /// Call only after the worker has released its capture/encoder resources.
    pub(crate) fn end_gpu_work(&mut self) {
        self._scheduling = None;
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.end_gpu_work();
        unsafe {
            CoUninitialize();
        }
    }
}

pub(crate) use crate::media::encoding::{Encoded, FrameControl};

pub(crate) enum Encoder {
    Nvidia(super::nvenc::Encoder),
    Amd(super::amf::Encoder),
    Intel(super::qsv::Encoder),
    Software(Box<super::software_encoder::Encoder>),
}
impl Encoder {
    pub(crate) fn reconfigure_stream(
        &mut self,
        device: &ID3D11Device,
        size: (u32, u32),
        format: super::format::Format,
        rate: super::format::Rate,
        color: super::format::Color,
    ) -> Result<bool> {
        match self {
            Self::Intel(encoder) => encoder.reconfigure_stream(device, size, format, rate, color),
            Self::Nvidia(encoder) => encoder.reconfigure_stream(device, size, format, rate, color),
            _ => Ok(false),
        }
    }
    pub(crate) fn hardware_format(
        device: &ID3D11Device,
        size: (u32, u32),
        format: super::format::Format,
        rate: super::format::Rate,
        color: super::format::Color,
    ) -> Result<Self> {
        Self::hardware_within(device, size, None, format, rate, color)
    }
    /// A hardware encoder that later changes to sizes within `room` on the
    /// same session where the driver allows (`reconfigure_stream`).
    pub(crate) fn hardware_within(
        device: &ID3D11Device,
        size: (u32, u32),
        room: Option<(u32, u32)>,
        format: super::format::Format,
        rate: super::format::Rate,
        color: super::format::Color,
    ) -> Result<Self> {
        unsafe {
            let dxgi: windows::Win32::Graphics::Dxgi::IDXGIDevice = device.cast()?;
            let desc = dxgi.GetAdapter()?.GetDesc()?;
            use super::format::Backend;
            match hardware_backend(desc.VendorId) {
                Some(Backend::Nvidia) => Ok(Self::Nvidia(super::nvenc::Encoder::new_within(
                    device, size, room, rate, format, color,
                )?)),
                Some(Backend::Amd) => Ok(Self::Amd(super::amf::Encoder::new(
                    device, size, format, rate, color,
                )?)),
                Some(Backend::Intel) => Ok(Self::Intel(super::qsv::Encoder::new(
                    device, size, format, rate, color,
                )?)),
                _ => anyhow::bail!("{}", t().system.encode_no_hardware_candidate),
            }
        }
    }
    pub(crate) fn software_format(
        device: &ID3D11Device,
        size: (u32, u32),
        format: super::format::Format,
        rate: super::format::Rate,
    ) -> Result<Self> {
        Ok(Self::Software(Box::new(
            super::software_encoder::Encoder::new(device, size, format, rate)?,
        )))
    }
    pub(crate) fn implementation(&self) -> i32 {
        match self {
            Self::Nvidia(_) => 0,
            Self::Amd(_) => 1,
            Self::Intel(_) => 2,
            Self::Software(_) => 5,
        }
    }
    pub(crate) fn maximum_size(&self) -> (u32, u32) {
        match self {
            Self::Nvidia(e) => e.maximum_size(),
            Self::Amd(e) => e.maximum_size(),
            Self::Intel(e) => e.maximum_size(),
            Self::Software(encoder) => encoder.maximum_size(),
        }
    }
    pub(crate) fn configure_rate(&mut self, rate: super::format::Rate) -> Result<bool> {
        match self {
            Self::Nvidia(e) => e.configure_rate(rate),
            Self::Amd(e) => e.configure(rate),
            Self::Intel(e) => e.configure(rate),
            Self::Software(encoder) => encoder.configure(rate),
        }
    }
    pub(crate) fn encode(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp: i64,
        keyframe: bool,
    ) -> Result<Vec<Encoded>> {
        self.encode_cancellable(
            texture,
            timestamp,
            keyframe,
            &std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
    }
    pub(crate) fn encode_cancellable(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp: i64,
        keyframe: bool,
        cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<Encoded>> {
        self.encode_with(
            texture,
            timestamp,
            FrameControl {
                keyframe,
                ..Default::default()
            },
            cancel,
        )
    }
    /// Long-term reference slots this encoder marks and predicts from on
    /// request (0: keyframes only).
    pub(crate) fn ltr_slots(&self) -> u8 {
        match self {
            Self::Nvidia(e) => e.ltr_slots(),
            Self::Amd(e) => e.ltr_slots(),
            Self::Intel(e) => e.ltr_slots(),
            Self::Software(_) => 2,
        }
    }
    pub(crate) fn encode_with(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp: i64,
        control: FrameControl,
        cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<Encoded>> {
        // Without long-term references a recovery frame is a keyframe.
        let keyframe = control.keyframe || (control.use_ltr.is_some() && self.ltr_slots() == 0);
        if keyframe && let Self::Software(e) = self {
            e.request_keyframe();
        }
        ensure!(
            !cancel.load(std::sync::atomic::Ordering::Acquire),
            "{}",
            t().system.encode_cancelled
        );
        match self {
            Self::Software(e) => e.encode(texture, timestamp, keyframe, control, cancel),
            Self::Nvidia(e) => e.encode(texture, timestamp, control),
            Self::Amd(e) => e.encode(texture, timestamp, keyframe, control, cancel),
            Self::Intel(e) => e.encode(texture, timestamp, keyframe, control, cancel),
        }
    }
}
