//! Host display policy. The backend supplies snapshots, serializes native
//! mutations, and persists recovery intent before changing any device.
use crate::i18n::t;
use crate::media::capture::Screen;
use anyhow::{Context, Result, ensure};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub mod fallback;
mod layout;
mod lifecycle;
mod recovery;
mod request;
pub use layout::{Preference, SavedTarget, SavedTopology, Virtual};
pub use lifecycle::Cleanup;
pub use recovery::{Journal, ModeChange};
pub use request::{Capture, Refused, capture_request, display_request, refuse};

#[cfg(test)]
mod tests;

/// Logical participants share one layout, irrespective of other references
/// held by capture workers. The last one releases it.
pub struct LayoutUsers {
    closed: AtomicBool,
    users: AtomicUsize,
}

impl Default for LayoutUsers {
    fn default() -> Self {
        Self {
            closed: AtomicBool::new(false),
            users: AtomicUsize::new(1),
        }
    }
}

impl LayoutUsers {
    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
    pub fn shared(&self) -> bool {
        self.users.load(Ordering::Acquire) > 1
    }
    pub fn attach(&self) -> bool {
        if self.closed() {
            return false;
        }
        self.users.fetch_add(1, Ordering::AcqRel);
        true
    }
    /// Only the last release is responsible for the native rollback.
    pub fn release(&self) -> bool {
        self.users.fetch_sub(1, Ordering::AcqRel) == 1 && !self.closed.swap(true, Ordering::AcqRel)
    }
}

pub fn primary(screens: &[Screen]) -> Option<&Screen> {
    screens.iter().find(|s| s.primary).or(screens.first())
}

/// Later participants reuse the first screen if it is still identifiable.
pub fn select_existing<'a>(screens: &'a [Screen], previous: &Screen) -> Result<&'a Screen> {
    screens
        .iter()
        .find(|s| s.identity.is_some() && s.identity == previous.identity)
        .or_else(|| primary(screens))
        .context(t().features.screen_none_available)
}

pub fn select_initial<'a>(screens: &'a [Screen], fallback: Option<&Screen>) -> Result<&'a Screen> {
    match fallback {
        Some(fallback) => screens.iter().find(|s| s.identity == fallback.identity),
        None => primary(screens),
    }
    .context(t().features.screen_requested_unavailable)
}

pub fn fallback_size(display: Option<(u32, u32)>) -> (u32, u32) {
    display
        .filter(|&(w, h)| w > 0 && h > 0)
        .unwrap_or((1920, 1080))
}

fn valid_size((w, h): (u32, u32)) -> bool {
    (2..=16384).contains(&w) && (2..=16384).contains(&h)
}

pub fn validate_modes(modes: &[(u32, u32)]) -> Result<()> {
    ensure!(
        !modes.is_empty() && modes.len() <= 64 && modes.iter().copied().all(valid_size),
        "{}",
        t().features.screen_virtual_mode_invalid
    );
    Ok(())
}

const MAX_SCREENS: usize = 5;
const MAX_MANUAL: usize = 3;

impl Preference {
    pub fn check_capacity(&self, existing: usize) -> Result<()> {
        ensure!(
            self.manual.len() <= MAX_MANUAL && self.manual.len() + existing <= MAX_SCREENS,
            "{}",
            t().features.screen_saved_layout_too_many
        );
        Ok(())
    }
}
