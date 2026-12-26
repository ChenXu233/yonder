//! Messages and live state shared by native clients.

pub mod network_control;
#[cfg(feature = "controller")]
pub mod participants;
pub mod remote_cursor;
#[cfg(feature = "controller")]
pub mod remote_input;
#[cfg(feature = "controller")]
pub mod remote_upgrade;
#[cfg(feature = "controller")]
pub mod viewer_shortcuts;
#[cfg(feature = "controller")]
pub mod viewing_settings;
pub mod wol;

#[cfg(feature = "host")]
pub mod host {
    pub mod access;
    pub mod annotation;
    pub mod assist;
    pub mod audio;
    pub mod cameras;
    pub mod clipboard;
    pub mod displays;
    pub mod forwarding;
    pub mod input;
    pub mod microphone;
    pub mod notifications;
    pub mod operations;
    pub mod participants;
    pub mod screens;
    pub mod settings;
    pub mod shared_view;

    pub(crate) fn lock<T>(value: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        value.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub mod stream_control {
    pub mod camera;
    pub mod control_turn;
    #[cfg(feature = "host")]
    pub mod publisher;
    #[cfg(feature = "controller")]
    pub mod controller;
    #[cfg(feature = "controller")]
    pub mod display;
    pub mod quality;
    pub mod wire;

    pub const MAX_CUSTOM_BITRATE_MBPS: u32 = 500;
}

pub mod clipboard {
    pub mod exchange;
    pub mod memory;
    pub mod relay;
    mod transport;
    pub mod wire;
    pub use transport::{Backend, Clipboard, Session, Snapshot, is_bulk, reject_request};

    pub const MAX_FILES: usize = 100_000;
}

pub mod drag_drop;

pub mod file_transfer {
    #[cfg(feature = "host")]
    pub mod host;
    #[cfg(feature = "controller")]
    pub mod service;
    #[cfg(any(feature = "controller", feature = "host"))]
    pub mod storage;
    #[cfg(feature = "controller")]
    mod tasks;
    #[cfg(feature = "controller")]
    pub mod controller;
    pub mod model;
    pub mod plan;
    #[cfg(feature = "controller")]
    pub mod state;
    pub mod wire;

    use std::sync::{Mutex, MutexGuard};
    use std::time::Duration;

    pub fn lock<T>(v: &Mutex<T>) -> MutexGuard<'_, T> {
        v.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// How long a request waits for its response.
    pub const TIMEOUT: Duration = Duration::from_secs(60);
}

pub mod port_mapping {
    #[cfg(feature = "host")]
    pub mod host;
    #[cfg(feature = "controller")]
    pub mod service;
    pub mod rules;
    #[cfg(feature = "controller")]
    pub mod store;
    pub mod transport;
    pub mod wire;
}

#[cfg(feature = "controller")]
pub mod chat {
    pub mod cache;
    pub mod list;
    pub mod service;
    pub mod emoji;
    pub mod markdown;
    pub mod state;
    #[cfg(feature = "publish")]
    pub mod voice_link;
}

#[cfg(all(feature = "controller", feature = "publish"))]
pub mod voice {
    pub mod keys;
    pub mod session;
    pub mod settings;
    pub mod uplink;
    pub mod video;
}
