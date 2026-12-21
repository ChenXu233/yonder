//! Remote diagnostic bundle (DIAGNOSTICS v2, `docs/protocol/v2-design.md`
//! §8.4): `DIAGNOSTICS` frames on the session channel; the archive streams as
//! `TRANSFER{kind: DIAGNOSTICS}` on the bulk channel, paced by the
//! controller's `FLOW` credits. The host only ever sends its own redacted
//! bundle; no remote paths or arbitrary file requests are accepted.
pub mod wire;
#[cfg(feature = "host")]
pub mod host;

#[cfg(feature = "controller")]
mod controller;
#[cfg(feature = "controller")]
pub use controller::{Controller, Phase, Snapshot};
#[cfg(feature = "controller")]
pub mod service;

/// Maximum period of silence while awaiting remote data or credit.
pub const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(any(feature = "host", feature = "controller"))]
fn lock<T>(value: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}
