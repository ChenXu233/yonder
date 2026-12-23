//! The Android controller's UI: the Windows client's visual language in
//! touch-sized pieces. Every module here is plain egui, so it builds and can
//! be rendered off-device as well as inside the APK.

pub mod branding;
pub mod controls;
pub mod devices;
pub mod direct_touch;
pub mod gesture;
pub mod hud;
pub mod icons;
pub mod keys;
pub mod layout;
pub mod login;
pub mod notices_ui;
pub mod panels;
pub mod settings;
pub mod theme;
pub mod trackpad;
pub mod transport;
pub mod viewer;
pub mod viewport;
