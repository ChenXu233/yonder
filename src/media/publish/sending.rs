//! Bind the shared publisher's optional pacing timer to this device.
use crate::platform::deadline::Timer;
use farwing_net::send::Config;

pub(crate) fn config() -> Config {
    Config {
        probe_timer: Some(|wake| Ok(Box::new(Timer::new(wake)?))),
        ..farwing_client_core::media::publish::sending::config()
    }
}
