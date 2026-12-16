//! Windows GUI ownership and shared application controls.
pub(crate) mod branding;
#[cfg(target_os = "linux")]
pub(crate) mod login;
#[cfg(target_os = "linux")]
pub(crate) mod log_settings;

#[cfg(all(windows, feature = "desktop"))]
mod app;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use app::{App, WindowConfig};
#[cfg(any(feature = "desktop", target_os = "linux"))]
pub(crate) mod center_icon;
#[cfg(feature = "controller")]
#[cfg(windows)]
pub(crate) mod chrome;
#[cfg(feature = "controller")]
pub(crate) mod controls;
#[cfg(any(feature = "desktop", target_os = "linux"))]
pub(crate) mod device_list;
#[cfg(any(feature = "desktop", target_os = "linux"))]
pub(crate) mod device_visuals;
#[cfg(feature = "controller")]
pub(crate) mod fonts;
#[cfg(feature = "controller")]
pub(crate) mod shortcuts;
#[cfg(feature = "controller")]
pub(crate) mod theme;
#[cfg(feature = "controller")]
#[cfg(windows)]
pub(crate) mod window_manager;
#[cfg(feature = "controller")]
#[cfg(windows)]
use crate::platform::graphics as d3d11;

#[cfg(all(windows, feature = "desktop"))]
pub(crate) mod tray;
#[cfg(all(windows, feature = "desktop"))]
mod windows;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use crate::platform::voice_video::textures as video_textures;
#[cfg(all(windows, feature = "desktop"))]
use app::{AppFactory, AppSession};
#[cfg(all(windows, feature = "desktop"))]
use anyhow::Result;

#[cfg(all(windows, feature = "desktop"))]
pub(crate) fn run(config: WindowConfig, factory: AppFactory) -> Result<()> {
    windows::run(config, factory)
}
