//! Display and capture requests at the host boundary.
use crate::features::stream_control::wire::{
    CaptureControl, DisplayOp, DisplayRequest, display_reason,
};
use anyhow::Result;
use farwing_protocol::peer::error_code;

/// A refused request: the `PeerError` code and [`display_reason`] the
/// controller gets.
#[derive(Clone, Copy, Debug)]
pub struct Refused(pub &'static str, pub &'static str);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.1, self.0)
    }
}
impl std::error::Error for Refused {}

pub fn refuse(code: &'static str, reason: &'static str) -> anyhow::Error {
    Refused(code, reason).into()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Capture {
    Stop(i32),
    Resume,
    Start { id: i32, track: Option<usize> },
}

pub fn capture_request(
    request: &CaptureControl,
    camera: impl FnOnce(i32) -> bool,
    can_view: impl FnOnce() -> bool,
) -> Result<Capture> {
    if !request.start {
        return Ok(Capture::Stop(request.screen_id));
    }
    // A camera checks its separate grant when opened.
    if !camera(request.screen_id) && !can_view() {
        return Err(refuse(error_code::FORBIDDEN, display_reason::NOT_ALLOWED));
    }
    if request.screen_id == -1 {
        return Ok(Capture::Resume);
    }
    let track = request
        .track
        .map(|track| {
            usize::try_from(track)
                .ok()
                .filter(|track| *track < crate::media::desktop_tracks::VIDEO.len())
                .ok_or_else(|| refuse(error_code::BAD_REQUEST, display_reason::INVALID))
        })
        .transpose()?;
    Ok(Capture::Start {
        id: request.screen_id,
        track,
    })
}

pub fn display_request(
    request: DisplayRequest,
    can_change: impl FnOnce() -> bool,
    can_expand: impl FnOnce() -> bool,
    updating: impl FnOnce() -> bool,
) -> Result<DisplayOp> {
    let op = request
        .op
        .ok_or_else(|| refuse(error_code::BAD_REQUEST, display_reason::INVALID))?;
    let allowed = match op {
        DisplayOp::AddVirtual(_) | DisplayOp::EnterExclusive(_) => can_expand(),
        _ => can_change(),
    };
    if !allowed {
        return Err(refuse(error_code::FORBIDDEN, display_reason::NOT_ALLOWED));
    }
    // An update already took a snapshot that cannot reflect further changes.
    if updating() {
        return Err(refuse(error_code::BUSY, display_reason::UPDATING));
    }
    let size = match &op {
        DisplayOp::SetMode(mode) => (mode.width, mode.height),
        DisplayOp::AddVirtual(add) | DisplayOp::EnterExclusive(add) => (add.width, add.height),
        _ => return Ok(op),
    };
    if !super::valid_size(size) {
        return Err(refuse(error_code::BAD_REQUEST, display_reason::INVALID));
    }
    Ok(op)
}
