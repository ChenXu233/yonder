//! A backend keeps native devices, transfer guards and encoders on the capture thread.
use crate::media::capture::{Frame, FrameSource, Source};
use crate::media::encoding::{Encoded, FrameControl, Rate};
use crate::media::publish::encode_group::Key;
use crate::media::publish::format::{Color, Format};
use anyhow::Result;
use std::sync::{Arc, atomic::AtomicBool};

/// Source and encoder for one shared stream. The capture thread creates the
/// backend and drops it after the transfer, encoder and source. Devices need
/// not be Send or Sync. Retuning keeps the adapter, backend and format fixed,
/// so a device can be cached until reset or shutdown.
pub trait Backend: Sized + 'static {
    type Device: PartialEq;
    type Texture: Clone;
    type Encoder: Encoder<Self>;
    type Transfer;
    /// Holds the delivered frame until the encoder finishes reading it.
    type Delivery: AsRef<Frame<Self::Texture>>;

    fn new() -> Result<Self>;
    fn open(&mut self, source: &Source, gpu_compatibility: bool) -> Result<Box<Frames<Self>>>;
    fn encoding_device(
        &mut self,
        source: &Self::Device,
        descriptor: &Source,
        key: &Key,
    ) -> Result<Self::Device>;
    fn device_lost(device: &Self::Device) -> bool;
    fn reset_device(&mut self);
    fn open_encoder(
        &mut self,
        device: &Self::Device,
        key: &Key,
        size: (u32, u32),
        initial: Rate,
        color: Color,
    ) -> Result<Self::Encoder>;
    /// Only used across distinct devices. None means all delivery slots are busy.
    fn transfer(
        transfer: &mut Option<Self::Transfer>,
        source: &Self::Device,
        destination: &Self::Device,
        frame: &Frame<Self::Texture>,
        stop: &AtomicBool,
    ) -> Result<Option<Self::Delivery>>;
}

pub type Frames<B> =
    dyn FrameSource<Device = <B as Backend>::Device, Frame = Frame<<B as Backend>::Texture>>;

pub trait Encoder<B: Backend> {
    fn implementation(&self) -> i32;
    fn maximum_size(&self) -> (u32, u32);
    fn ltr_slots(&self) -> u8;
    /// Returning false requests a rebuild after the current encoder is dropped.
    fn reconfigure_stream(
        &mut self,
        device: &B::Device,
        size: (u32, u32),
        format: Format,
        initial: Rate,
        color: Color,
    ) -> Result<bool>;
    /// A rate change can require a new keyframe.
    fn configure_rate(&mut self, rate: Rate) -> Result<bool>;
    fn encode_with(
        &mut self,
        texture: &B::Texture,
        timestamp_100ns: i64,
        control: FrameControl,
        stop: &Arc<AtomicBool>,
    ) -> Result<Vec<Encoded>>;
}
