//! Bind the shared publisher's optional pacing timer to this device.
use crate::platform::deadline::Timer;
#[cfg(feature = "host")]
pub(crate) use farwing_client_core::media::publish::sending::{
    Cipher, Owner, Sending, Timeline, seal_frame, spawn_feedback, spawn_reports, spawn_sending,
};
use farwing_net::send::Config;
#[cfg(feature = "host")]
use farwing_net::send::{Bounds, Transport};
#[cfg(feature = "host")]
use std::sync::Arc;
#[cfg(feature = "host")]
use tokio_util::sync::CancellationToken;

pub(crate) fn config() -> Config {
    Config {
        probe_timer: Some(|wake| Ok(Box::new(Timer::new(wake)?))),
        ..farwing_client_core::media::publish::sending::config()
    }
}

#[cfg(feature = "host")]
pub(crate) fn transport(
    requested: Arc<dyn Fn() -> bool + Send + Sync>,
    cancel: CancellationToken,
    bounds: Bounds,
) -> Transport {
    Transport::for_owner(requested, cancel, bounds, config())
}
