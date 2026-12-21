//! Keep clipboard permissions and drag grants separate even when the same
//! user-session backend carries both streams.
use super::{Settings, Status};
use crate::features::{clipboard::Clipboard, drag_drop::HostPolicy};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub(super) revision: u64,
    /// Automatic sync.
    settings: Settings,
    /// Manual `Pull` by this participant.
    pull: Settings,
    pub(super) drag: HostPolicy,
}
impl Default for Policy {
    fn default() -> Self {
        let off = Settings {
            enabled: false,
            files: false,
        };
        Self {
            revision: 0,
            drag: HostPolicy::default(),
            settings: off,
            pull: off,
        }
    }
}
/// Whether a frame belongs to the native drag endpoint rather than the
/// clipboard exchange.
pub(super) fn is_drag(data: &[u8]) -> bool {
    crate::protocol::drag_drop::is_packet(data)
        || crate::transport::transfer::kind_of(data) == Some(crate::transport::transfer::kind::DRAG)
}

#[derive(Serialize, Deserialize)]
pub struct Outbound {
    pub revision: u64,
    pub native: bool,
    pub bulk: bool,
    pub data: Vec<u8>,
}

impl Policy {
    pub fn update(&mut self, settings: Settings, pull: Settings, drag: HostPolicy) -> bool {
        let changed = self.drag != drag || self.settings != settings || self.pull != pull;
        self.drag = drag;
        if self.settings != settings || self.pull != pull {
            self.revision = self.revision.wrapping_add(1);
            self.settings = settings;
            self.pull = pull;
        }
        changed
    }

    pub fn incoming(&self, data: Vec<u8>) -> Outbound {
        let native = is_drag(&data);
        let revision = if native {
            self.drag.token
        } else {
            self.revision
        };
        Outbound {
            revision,
            native,
            bulk: false,
            data,
        }
    }

    pub fn accept(&self, packet: Outbound) -> Option<Vec<u8>> {
        let current = if packet.native {
            self.drag.token
        } else {
            self.revision
        };
        (packet.revision == current).then_some(packet.data)
    }

    pub fn active(&self) -> bool {
        self.settings.enabled || self.pull.enabled || self.drag.enabled
    }

    /// Reply without accessing a user clipboard before sign-in.
    pub fn unavailable(&self, packet: Option<&[u8]>) -> Result<Option<Outbound>> {
        Ok(packet
            .filter(|p| !is_drag(p))
            .map(crate::features::clipboard::reject_request)
            .transpose()?
            .flatten()
            .map(|data| Outbound {
                revision: self.revision,
                native: false,
                bulk: false,
                data,
            }))
    }

    pub fn current(&self, packet: &Outbound) -> bool {
        if !packet.native {
            return packet.revision == self.revision;
        }
        if packet.revision != self.drag.token {
            return false;
        }
        // While disabled only drag teardown passes; file data (raw `TRANSFER`
        // frames are not drag packets) and file lists are held back.
        self.drag.enabled
            || crate::protocol::drag_drop::decode(&packet.data)
                .ok()
                .flatten()
                .is_some_and(|p| {
                    !matches!(
                        p.payload,
                        Some(
                            crate::protocol::drag_drop::Payload::Files(_)
                                | crate::protocol::drag_drop::Payload::Begin(_)
                        )
                    )
                })
    }

    pub(super) fn sync_changed(&self, next: &Self) -> bool {
        self.revision != next.revision || self.settings != next.settings || self.pull != next.pull
    }

    pub(super) fn apply(&self, clipboard: &Clipboard, desktop: bool) -> Result<()> {
        // The exchange runs for automatic sync or manual pull; only automatic
        // sync offers local copies and applies the participant's copies.
        // Remain inactive until the desktop is available.
        let ready = (self.settings.enabled || self.pull.enabled) && desktop;
        let auto = self.settings.enabled && desktop;
        let files = (self.settings.enabled && self.settings.files)
            || (self.pull.enabled && self.pull.files);
        clipboard.host_role();
        clipboard.set_enabled(true)?;
        clipboard.set_files(true);
        clipboard.policy(ready, auto, files);
        Ok(())
    }
}

pub(super) fn snapshot(clipboard: &Clipboard) -> Status {
    let state = clipboard.snapshot();
    Status {
        // Shown as "clipboard synchronizing": automatic sync only.
        active: state.auto,
        files: state.auto && state.files,
        error: state.error,
        dragging: false,
    }
}
