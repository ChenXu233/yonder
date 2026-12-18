//! Sound for voice channels and calls. The application can supply device
//! behavior that is outside CPAL, such as system loopback for the AEC.
pub mod capture;
pub mod engine;
pub mod share;
pub mod sounds;

use crate::BLOCK;
use anyhow::Result;
use std::sync::OnceLock;

/// Blocks from the call's output device, 48 kHz interleaved stereo.
/// The capture worker drains this before each batch of microphone samples.
/// Drop the object to end its subscription.
pub trait EchoReference {
    fn pop(&self) -> Option<[f32; BLOCK * 2]>;
}

/// Local audio and key state. These methods can be called off the UI thread.
pub trait DeviceHooks: Send + Sync + 'static {
    /// Configure the selected devices before starting a call.
    fn before_call(&self, _input: Option<&str>, _output: Option<&str>) {}
    /// Called on the capture thread only when echo cancellation is requested.
    fn echo_reference(&self, _output: Option<&str>) -> Result<Option<Box<dyn EchoReference>>> {
        Ok(None)
    }
    /// A push-to-talk, mute or deafen key stored in the local profile.
    fn key_down(&self, _key: u16) -> bool {
        false
    }
}

static HOOKS: OnceLock<Box<dyn DeviceHooks>> = OnceLock::new();

/// Register once at startup. Without hooks, activity mode and normal audio
/// devices still work, but no output reference or key state is available.
pub fn set_device_hooks(hooks: impl DeviceHooks) {
    let _ = HOOKS.set(Box::new(hooks));
}

fn hooks() -> Option<&'static dyn DeviceHooks> {
    HOOKS.get().map(|hooks| &**hooks)
}
