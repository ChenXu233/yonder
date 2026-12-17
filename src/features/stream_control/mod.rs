//! SESSION messages are shared. Each role owns its end of the conversation.
pub use farwing_client_core::features::stream_control::MAX_CUSTOM_BITRATE_MBPS;
#[cfg(feature = "host")]
pub(crate) use farwing_client_core::features::stream_control::control_turn;
pub(crate) use farwing_client_core::features::stream_control::{camera, wire};

#[cfg(feature = "controller")]
mod controller;
#[cfg(feature = "controller")]
pub use controller::*;

#[cfg(feature = "host")]
pub(crate) mod publisher;
