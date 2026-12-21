//! Farwing signalling, NAT traversal, RTC connections, data channels and media transport.

pub mod av1;
pub mod channel;
pub mod chat;
mod codec_parameters;
pub mod dial;
pub mod fct;
pub mod fec_policy;
pub mod frame_meta;
pub mod framing;
pub mod http;
pub mod nat;
pub mod rsfec;
pub mod rtc;
pub mod rtcp_timing;
pub mod send;
pub mod signal;
pub mod timing;
pub mod tls;
pub mod video_color;
pub mod video_format;
pub mod video_receiver;
pub mod ws;

static PRODUCT_NAME: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Set the ASCII product token before creating HTTP clients or gateway mappings.
pub fn set_product_name(name: &'static str) {
    assert!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let _ = PRODUCT_NAME.set(name);
}

pub fn product_name() -> &'static str {
    PRODUCT_NAME.get().copied().unwrap_or("Farwing")
}
